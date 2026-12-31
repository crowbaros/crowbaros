// SPDX-License-Identifier: MIT
mod copies;
mod nested;
mod paired;
mod teams;

use super::fixtures::*;
use super::{Scene, Then, videos, viewed};
use crate::{
    agent::{
        AgentEvent, AgentIntent, ShareAudit, ShareRequest, ThreadAction,
        controller::BriefPlace,
        types::{
            ActState, ModeInfo, Offer, Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState,
            ResumedThread, StatusInfo, TurnState, unix_now,
        },
    },
    compositor::{ActiveWindowUse, Client, ShareAllowance, Snapshot, Workspace},
};

pub(super) fn scene(name: &str) -> Scene {
    if let Some(scene) = super::notes::scene(name)
        .or_else(|| super::folders::scene(name))
        .or_else(|| nested::scene(name))
        .or_else(|| copies::scene(name))
    {
        return scene;
    }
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
        let settings = instances_for(thread.instance.as_deref());
        vec![
            connected(Some(thread)),
            home(),
            settings,
            threads(front),
            offer(),
            efforts(),
            commands(&id),
        ]
    };
    let answered = |thread: ResumedThread| Scene {
        events: with(thread),
        then: Vec::new(),
    };
    match name {
        "delegate-picker" | "delegate-empty" | "role-picker" | "team-picker" | "team-manage" | "team-return" => {
            use crowbar_protocol::lever::{
                DelegateAccess, DelegateCapacity, DelegateModel, DelegateStatus, DelegateTarget,
            };
            let mut thread = resumed(
                "t-review",
                "Check the retry limit",
                "/home/crowbar/checkouts/tide",
                vec![turn(
                    1,
                    "Where is the retry limit set?",
                    "The worker retries a failed job three times. The limit is in the queue settings.",
                    TurnState::Done,
                    (90, 80),
                )],
            );
            if name == "role-picker" {
                thread.instance = Some("claude-code".into());
                thread.session_instance.clone_from(&thread.instance);
                thread.harness_name = Some("Claude Code".into());
                thread.mode = Some("auto".into());
            }
            let key = crate::agent::types::DelegateTargetsKey {
                project: None,
                thread: Some(thread.thread.clone()),
                cwd: Some(thread.cwd.clone()),
                parent_instance: thread.instance.clone(),
                parent_mode: thread.mode.clone(),
            };
            let available = name != "delegate-empty";
            let mut targets: Vec<_> = if available {
                [
                    ("opencode", "OpenCode", "Astra", DelegateAccess::Parent),
                    ("codex", "Codex", "GPT-5.4", DelegateAccess::Commands),
                    (
                        "claude-code",
                        "Claude Code",
                        "Sonnet",
                        DelegateAccess::CommandsWithScratch,
                    ),
                ]
                .into_iter()
                .map(|(instance, name, model, access)| {
                    let can = if access.limited() {
                        access.description()
                    } else {
                        "Can change files and run commands with network access."
                    };
                    let mode = if access.limited() {
                        "read-only+never"
                    } else {
                        "ask-first"
                    };
                    DelegateTarget {
                        instance: instance.into(),
                        name: name.into(),
                        status: DelegateStatus::Available,
                        detail: None,
                        access: Some(access),
                        mode: Some(mode.into()),
                        allows: Some(format!("{can} The harness can contact its provider.")),
                        why: access.limited().then(|| {
                            "Lever can’t match this harness to the parent’s access, so this delegate can only read."
                                .into()
                        }),
                        messages: false,
                        models: vec![DelegateModel {
                            id: model.into(),
                            efforts: Some(vec!["high".into()]),
                        }],
                        read_only: None,
                    }
                })
                .collect()
            } else {
                Vec::new()
            };
            if name == "role-picker" {
                targets[0].mode = Some("full-access".into());
                targets[0].why =
                    Some("This harness has no Auto mode. Nothing will review this delegate’s work.".into());
            }
            if !name.starts_with("delegate-") {
                teams::readers(&mut targets);
            }
            let mut then = match name {
                "role-picker" => vec![Then::Draft("Check @\"/work/reviewer\" @reviewer")],
                "team-picker" => vec![Then::Draft("Check the retry tests @second-look")],
                "team-return" => vec![Then::Draft("Check the revised figures @return")],
                "team-manage" => teams::manage(&targets),
                _ => vec![Then::Draft("Check the retry tests with @")],
            };
            let saved = (!name.starts_with("delegate-")).then(|| teams::saved(&targets));
            then.push(Then::Event(Box::new(AgentEvent::DelegateTargets {
                saved,
                parent_mode: thread.mode.clone().unwrap_or_default(),
                key,
                targets,
                capacity: available.then_some(DelegateCapacity {
                    limit: 3,
                    active: 1,
                    available: 2,
                    branch: None,
                    project: None,
                    depth: None,
                }),
            })));
            Scene {
                events: with(thread),
                then,
            }
        }
        "thread" => Scene {
            events: with(chrome_thread()),
            then: Vec::new(),
        },
        "follow-up" | "follow-up-taken" => Scene {
            events: with(follow_up_thread(name == "follow-up-taken", false)),
            then: Vec::new(),
        },
        "follow-up-runs-on" => Scene {
            events: with(follow_up_thread(true, true)),
            then: vec![
                action(ThreadAction::WorkBurst("burst:a1".into())),
                action(ThreadAction::Act("a1".into())),
            ],
        },
        "follow-up-list" => Scene {
            events: with(follow_up_thread(false, false)),
            then: vec![
                Then::Intent(AgentIntent::DraftChanged("Then import my bookmarks".into())),
                Then::Intent(AgentIntent::Enter),
                action(ThreadAction::List),
            ],
        },
        "thread-more" => Scene {
            events: with(chrome_thread()),
            then: vec![action(ThreadAction::HeaderMenu)],
        },
        "generated-image"
        | "generated-image-missing"
        | "viewed-reply"
        | "viewed-image"
        | "viewed-images"
        | "viewed-image-removed"
        | "viewed-image-full"
        | "viewed-images-subagent"
        | "video"
        | "video-no-still"
        | "video-long-name"
        | "video-failed" => {
            let thread = match name {
                "viewed-image" | "viewed-image-full" => viewed::one(),
                "viewed-images" => viewed::many(),
                "viewed-reply" => viewed::reply(),
                "viewed-image-removed" => viewed::removed(),
                "viewed-images-subagent" => viewed::subagent(),
                "video" => videos::one(),
                "video-no-still" => videos::no_still(),
                "video-long-name" => videos::long_name(),
                "video-failed" => videos::failed(),
                _ => generated_image_thread(name == "generated-image-missing"),
            };
            let mut row = summary(&thread.thread, &thread.title, HOME, "done", 24, 0);
            row.side.clone_from(&thread.side);
            let id = thread.thread.clone();
            let mut events = with(thread);
            for event in &mut events {
                if let AgentEvent::Threads { threads, .. } = event {
                    threads.insert(0, row.clone());
                }
            }
            let mut then = Vec::new();
            if name.starts_with("viewed") {
                then.push(Then::AnswerCommands);
            }
            if name == "viewed-image-full" {
                then.push(Then::Intent(quote(
                    &id,
                    "",
                    "Keep these in mind",
                    from_window("org.gnome.Loupe", "Settings before the change"),
                    &["window", "chart", "dusk", "window", "chart", "dusk"],
                )));
            }
            if name == "viewed-images-subagent" {
                then.push(action(ThreadAction::Subagent("sub-captures".into())));
            }
            Scene { events, then }
        }
        "timeline" | "timeline-expanded" => {
            let thread = timeline_thread();
            let mut wait_child = on(
                summary("child-wait", "Check test coverage", HOME, "waiting", 10, 0),
                "codex",
                "Codex",
                "gpt-5.4",
            );
            wait_child.working = true;
            wait_child.parent = Some(Box::new(crowbar_protocol::lever::TaskParent {
                system_copy: None,
                fleet: None,
                access: crowbar_protocol::lever::DelegateAccess::Parent,
                mode: String::new(),
                thread: "t-timeline".into(),
                turn: 1,
                group: "retry-council".into(),
                task: "rev-wait".into(),
                independent: false,
                activity: None,
            }));
            let events = vec![
                connected(Some(thread)),
                home(),
                instances(),
                AgentEvent::Threads {
                    threads: vec![
                        summary("t-timeline", "Retry policy timeline", HOME, "done", 45, 1),
                        wait_child,
                    ],
                    finished: false,
                },
                offer(),
                efforts(),
                commands("t-timeline"),
            ];
            let then = if name == "timeline-expanded" {
                vec![
                    action(ThreadAction::Thought("th-standalone".into())),
                    action(ThreadAction::WorkBurst("burst:a-edit".into())),
                    action(ThreadAction::Subagent("sub-audit".into())),
                ]
            } else {
                Vec::new()
            };
            Scene { events, then }
        }
        "live-reasoning" => Scene {
            events: with(live_reasoning_thread()),
            then: vec![action(ThreadAction::Thought("lr-thought-1".into()))],
        },
        "live-command-tail" => Scene {
            events: with(live_command_tail_thread()),
            then: vec![
                action(ThreadAction::Act("lc-cmd-1".into())),
                action(ThreadAction::Waits),
            ],
        },
        "live-compaction" => Scene {
            events: with(live_compaction_thread()),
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
        "request-thread" | "request-thread-chosen" | "request-thread-read" => Scene {
            events: with(thread_choice_thread(name == "request-thread-read")),
            then: if name == "request-thread-chosen" {
                vec![Then::ChooseThread("t-long")]
            } else {
                Vec::new()
            },
        },
        "delegate-ask" | "delegate-ask-group" | "delegate-paired-ask" => {
            let (title, detail) = match name {
                "delegate-paired-ask" => (crowbar_protocol::lever::HANDOFF_TITLE.to_owned(), paired::card()),
                "delegate-ask-group" => (crowbar_protocol::lever::give_work_title(2), GROUP_CARD.into()),
                _ => (crowbar_protocol::lever::give_work_title(1), WORK_CARD.into()),
            };
            let mut t = turn(
                1,
                "Fix the retry limit and have it checked.",
                "I’ll hand this over and check the result.",
                TurnState::Working,
                (15, 0),
            );
            t.requests.push(Request {
                secret: None,
                choice: None,
                note: None,
                id: "give".into(),
                act: None,
                subagent: None,
                kind: "other".into(),
                title,
                detail,
                path: None,
                answers: [("once", "Allow once"), ("no", "Decline")]
                    .map(|(answer, name)| RequestAnswer {
                        answer: answer.into(),
                        name: name.into(),
                    })
                    .into(),
                questions: Vec::new(),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
            });
            Scene {
                events: with(resumed(
                    "t-give",
                    "Fix the retry limit",
                    "/home/crowbar/checkouts/tide",
                    vec![t],
                )),
                then: Vec::new(),
            }
        }
        "request-warning" | "request-scope" => {
            let mut t = turn(1, "Show which files changed.", "", TurnState::Working, (15, 0));
            let mut choices = answers();
            if name == "request-scope" {
                choices[1].name = "Allow git diff in this folder for the rest of this session".into();
            } else {
                choices[1].name.push_str("\nA later command could run without asking.");
            }
            choices.push(RequestAnswer {
                answer: "never".into(),
                name: "Always reject".into(),
            });
            t.requests.push(Request {
                secret: None,
                choice: None,
                note: None,
                id: "changes".into(),
                act: None,
                subagent: None,
                kind: "command".into(),
                title: "Run a command".into(),
                detail: "git diff --stat".into(),
                path: None,
                answers: choices,
                questions: Vec::new(),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
            });
            Scene {
                events: with(resumed("t-changes", "Review changes", HOME, vec![t])),
                then: Vec::new(),
            }
        }
        "quote-comment" => {
            let mut thread = settled();
            thread.turns[0] = turn(
                1,
                "Can I use Chrome just for my account?",
                "Yes. Open **Settings → Default Apps → Web Browser** and choose **Google Chrome**. Other accounts keep their own settings.",
                TurnState::Done,
                (60, 41),
            );
            Scene {
                events: with(thread),
                then: vec![Then::CommentQuote("Settings → Default Apps → Web Browser")],
            }
        }
        "quote-structure" => {
            let mut thread = settled();
            let answer = "## Browser options\n\n- Chromium\n- Google Chrome\n\n| Setting | Choice |\n| --- | --- |\n| Links | Chrome |\n\n> Only your account changes.\n\n```sh\nxdg-settings get default-web-browser\n```";
            let words = "Browser options\n\nChromium\nGoogle Chrome\n\nSetting\tChoice\nLinks\tChrome\n\nOnly your account changes.\n\nxdg-settings get default-web-browser";
            thread.turns[0] = turn(1, "Which browsers can I use?", answer, TurnState::Done, (120, 104));
            let place = chrome_reply_place("", words, "")
                .and_then(|place| place.header())
                .unwrap_or_default();
            let quote = answer
                .lines()
                .map(|s| if s.is_empty() { ">".to_owned() } else { format!("> {s}") })
                .collect::<Vec<_>>()
                .join("\n");
            thread.turns.push(turn(
                2,
                &format!("{place}\n{quote}\n\nCan I switch back later?"),
                "Yes. Choose Chromium in Default Apps.",
                TurnState::Done,
                (60, 41),
            ));
            Scene {
                events: with(thread),
                then: Vec::new(),
            }
        }
        "quotes-sent" | "quotes-sent-details" => {
            let mut thread = settled();
            let from = "From Chromium \u{2014} images - Google Search (window id: 0xc66, app_id: chromium, workspace: 1, url: https://www.google.com/search?q=images&oq=images&sourceid=chrome&ie=UTF-8):";
            let command = "xdg-mime default google-chrome.desktop \\";
            let code = chrome_reply_place(
                ", so this does the same thing:\n\n",
                command,
                "\n  x-scheme-handler/http x-schem",
            )
            .and_then(|place| place.header())
            .unwrap_or_default();
            let reply = chrome_reply_place(
                "I'll check which browser is the default now, and where that is set.\n\n",
                "Chromium is the default browser on Base",
                ", because the image ships it in /etc/xdg/mimeapps.list.",
            )
            .and_then(|place| place.header())
            .unwrap_or_default();
            thread.turns.push(turn(
                2,
                &format!(
                    "{from}\n\nUse this one for the header\n\n{from}\n\nWhat is this?\n\nFrom Terminal \u{2014} ~/Code/site (window id: 0x2a, app_id: foot, workspace: 1):\n> error[E0382]: borrow of moved value: `pages`\n\nWhy does this fail?\n\n{reply}\n> Chromium is the default browser on Base\n\nIs that still so after the update?\n\n{code}\n```sh\n{command}\n```\n\nDoes this need sudo?\n\nAnd tidy the page while you are there."
                ),
                "The first picture suits the header: it is wide enough to crop.",
                TurnState::Done,
                (60, 41),
            ));
            if let Some(sent) = thread.turns.last_mut() {
                let from = "Chromium \u{b7} images - Google Search";
                sent.images = vec![sent_picture("p-1", "dusk", from), sent_picture("p-2", "chart", from)];
            }
            Scene {
                events: with(thread),
                then: if name == "quotes-sent-details" {
                    vec![Then::ShowQuoteDetails("turn-user-2-source-0")]
                } else {
                    Vec::new()
                },
            }
        }
        "quotes-one"
        | "quotes-mixed"
        | "quotes-many"
        | "quotes-all"
        | "quotes-undo"
        | "quotes-clear"
        | "quote-edit"
        | "quote-edit-words"
        | "quote-edit-pictures" => {
            let thread = settled();
            let id = thread.thread.clone();
            let chrome = || from_window("google-chrome", "images - Google Search - Google Chrome");
            let mut then = vec![Then::Intent(quote(&id, "", "Interesting", chrome(), &["dusk"]))];
            if name != "quotes-one" {
                then.push(Then::Intent(quote_of_thread(
                    "A choice in your own ~/.config/mimeapps.list wins over that file",
                    "So my own file wins over the system one?",
                    None,
                )));
                then.push(Then::Intent(quote_of_thread(
                    "xdg-mime default google-chrome.desktop \\",
                    "",
                    Some("sh"),
                )));
            }
            if matches!(name, "quotes-many" | "quotes-all" | "quote-edit-pictures") {
                then.push(Then::Intent(quote(
                    &id,
                    "",
                    "Use these three as the reference for the dashboard: same bar spacing, the cyan for the newest month, and the sidebar from the last one",
                    from_window("org.gnome.Loupe", "Quarterly review"),
                    &["chart", "window", "dusk"],
                )));
                then.push(Then::Intent(quote(
                    &id,
                    "The default browser is the one that opens links from other apps, such as a link in a terminal or a chat.",
                    "Shorter",
                    from_window("chromium", "Default browser - Help - Chromium"),
                    &[],
                )));
                then.push(Then::Intent(quote(
                    &id,
                    "",
                    "",
                    from_window("foot", "~/Code/site"),
                    &["window"],
                )));
            }
            match name {
                "quote-edit" => then.push(Then::EditQuote(0)),
                "quote-edit-words" => then.push(Then::EditQuote(1)),
                "quotes-clear" => then.push(Then::Intent(AgentIntent::ClearQuotes)),
                "quotes-undo" => then.push(Then::RemoveQuoteAt(1)),
                "quote-edit-pictures" => then.push(Then::EditQuote(3)),
                "quotes-all" => then.push(Then::UnfoldQuotes),
                _ => {}
            }
            Scene {
                events: with(thread),
                then,
            }
        }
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
            second.share_requests = vec![ShareRequest {
                id: "sh-1".into(),
                kind: "window".into(),
                target: Some("0x3".into()),
                label: Some("Terminal — ~/Code/crowbaros".into()),
                hears: None,
                desktop_sound: false,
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
                placement: Default::default(),
                minimized: false,
                output: "Virtual-1".into(),
                thread: None,
                agent: false,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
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
            let files = Client {
                address: "0x4".into(),
                class: "com.crowbaros.Files".into(),
                title: "Projects".into(),
                workspace: Workspace { id: 2 },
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
                action(ThreadAction::WorkBurst("burst:clip-1".into())),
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
            second.share_requests = vec![ShareRequest {
                id: "sh-use-1".into(),
                kind: "use_window".into(),
                target: Some("0x3".into()),
                label: Some("Terminal — ~/Code/crowbaros".into()),
                hears: None,
                desktop_sound: false,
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
                placement: Default::default(),
                minimized: false,
                output: "Virtual-1".into(),
                thread: None,
                agent: false,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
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
            let files = Client {
                address: "0x4".into(),
                class: "com.crowbaros.Files".into(),
                title: "Projects".into(),
                workspace: Workspace { id: 2 },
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
                action(ThreadAction::WorkBurst("burst:use-1".into())),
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
                placement: Default::default(),
                minimized: false,
                output: "Virtual-1".into(),
                thread: None,
                agent: false,
            };
            let terminal = Client {
                address: "0x3".into(),
                class: "com.crowbaros.Terminal".into(),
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
        "project-list" | "project-activity" => Scene {
            events: project_list(name == "project-activity"),
            then: vec![
                action(ThreadAction::NewInProject("book".into())),
                Then::Intent(AgentIntent::DraftChanged("Check the closing paragraph".into())),
                action(ThreadAction::List),
            ],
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
        "list-guidance" | "list-guidance-all" | "list-guidance-off" => {
            let off = name == "list-guidance-off";
            let (thread, instance, harness) = if off {
                ("t-long", "claude-work", "Claude Work")
            } else {
                ("t-image", "claude-code", "Claude Code")
            };
            let show = |show| {
                action(ThreadAction::Guidance {
                    thread: thread.into(),
                    show,
                })
            };
            let mut then = vec![
                action(ThreadAction::List),
                Then::Details(thread),
                show(crate::agent::ShowGuidance::Summary),
                Then::Event(Box::new(guidance(thread, instance, harness, off))),
            ];
            if name == "list-guidance-all" {
                then.push(show(crate::agent::ShowGuidance::Everything));
            }
            Scene {
                events: with(chrome_thread()),
                then,
            }
        }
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
        "first-run-signed-out" => Scene {
            events: vec![
                AgentEvent::Connected {
                    status: status(false),
                    resumed: None,
                    preserved_thread: None,
                    resume_error: None,
                },
                signed_out(),
            ],
            then: Vec::new(),
        },
        "signed-out" => Scene {
            events: vec![connected(None), home(), threads("done"), signed_out()],
            then: vec![action(ThreadAction::New), Then::Draft("Find the largest folders")],
        },
        "first-run-no-harness" => Scene {
            events: vec![AgentEvent::Connected {
                status: StatusInfo {
                    harness_started: false,
                    harnesses: Vec::new(),
                    harness_ids: Vec::new(),
                    sign_in: Default::default(),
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
                use crowbar_protocol::lever::{
                    DEFAULT_OPENCODE_PROGRAM, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind,
                    InstanceModelsConfig, InstanceState, InstancesSnapshot,
                };
                let mut thread = settled();
                thread.mode = Some("full-access".into());
                let mut events = with(thread);
                events.push(AgentEvent::Instances(InstancesSnapshot {
                    copy_retention: Default::default(),
                    project_delegation: vec![],
                    delegation: Default::default(),
                    instances: vec![
                        HarnessInstanceStatus {
                            config: HarnessInstanceConfig {
                                id: "opencode".into(),
                                kind: HarnessKind::OpenCode,
                                name: "OpenCode".into(),
                                accent: "#6e9cd8".into(),
                                enabled: true,
                                program: DEFAULT_OPENCODE_PROGRAM.into(),
                                config_dir: None,
                                args: vec!["acp".into()],
                                env: Default::default(),
                                sensitive_env: Vec::new(),
                                free_hosted_models: true,
                                background_compaction: None,
                                prompt_suggestions: true,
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
                                background_compaction: None,
                                prompt_suggestions: true,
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
                }));
                events.push(AgentEvent::Offer(Offer {
                    instance: Some("acp-local".into()),
                    supported: true,
                    models: vec![model("local/coder-14b", "Coder 14B", "local", "Local")],
                    default_model: Some("local/coder-14b".into()),
                    free_hosted_models: false,
                    access_source: None,
                    requires_mode: false,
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
                use crowbar_protocol::lever::{
                    DEFAULT_OPENCODE_PROGRAM, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind,
                    InstanceModelsConfig, InstanceState, InstancesSnapshot,
                };
                vec![
                    connected(None),
                    home(),
                    threads("working"),
                    AgentEvent::Instances(InstancesSnapshot {
                        copy_retention: Default::default(),
                        project_delegation: vec![],
                        delegation: Default::default(),
                        instances: vec![
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "opencode".into(),
                                    kind: HarnessKind::OpenCode,
                                    name: "OpenCode".into(),
                                    accent: "#6e9cd8".into(),
                                    enabled: true,
                                    program: DEFAULT_OPENCODE_PROGRAM.into(),
                                    config_dir: None,
                                    args: vec!["acp".into()],
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: true,
                                    background_compaction: None,
                                    prompt_suggestions: true,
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
                                    background_compaction: None,
                                    prompt_suggestions: true,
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
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("acp-local".into()),
                        supported: true,
                        models: vec![model("local/coder-14b", "Coder 14B", "local", "Local")],
                        default_model: Some("local/coder-14b".into()),
                        free_hosted_models: false,
                        access_source: None,
                        requires_mode: false,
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
                use crowbar_protocol::lever::{
                    EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
                    InstanceState, InstancesSnapshot, ModelInfo,
                };
                vec![
                    connected(None),
                    home(),
                    threads("working"),
                    AgentEvent::Instances(InstancesSnapshot {
                        copy_retention: Default::default(),
                        project_delegation: vec![],
                        delegation: Default::default(),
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
                                    background_compaction: None,
                                    prompt_suggestions: true,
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
                                    background_compaction: None,
                                    prompt_suggestions: true,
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
                        new_thread: crowbar_protocol::lever::NewThreadStart {
                            remembered_modes: Default::default(),
                            instance: Some("claude-code".into()),
                            model: Some("claude-opus-5-5".into()),
                            effort: None,
                            switches: [("ultracode".to_owned(), true)].into(),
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
                            ModelInfo {
                                switches: Some(claude_switches()),
                                ..model("claude-opus-5-5", "Claude Opus 5.5", "anthropic", "Anthropic")
                            },
                            model("claude-haiku-4-5", "Claude Haiku 4.5", "anthropic", "Anthropic"),
                        ],
                        default_model: Some("claude-sonnet-4-6".into()),
                        free_hosted_models: false,
                        access_source: None,
                        requires_mode: false,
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
                        access_source: None,
                        requires_mode: false,
                        modes: ["ask-first", "plan", "full-access"]
                            .into_iter()
                            .map(|id| ModeInfo {
                                id: id.into(),
                                name: String::new(),
                            })
                            .collect(),
                        steering: true,
                    }),
                    AgentEvent::Efforts {
                        instance: Some("claude-code".into()),
                        model: "claude-opus-5-5".into(),
                        efforts: [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("max", "Max")]
                            .into_iter()
                            .map(|(id, name)| EffortInfo {
                                id: id.into(),
                                name: name.into(),
                            })
                            .collect(),
                    },
                ]
            },
            then: vec![
                action(ThreadAction::New),
                Then::Intent(AgentIntent::Pick(crate::agent::slash::Run::PickEffort("high".into()))),
                Then::Picker,
            ],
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
                    secret: None,
                    choice: None,
                    note: None,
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
                            answer: None,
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
                            answer: None,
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
                    secret: None,
                    choice: None,
                    note: None,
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
                            answer: None,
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
                            answer: None,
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
        "request-question-answered" => answered(answered_questions(vec![settled_question(
            "r-store",
            &[("Which storage backend should hold background jobs?", Some("SQLite"))],
            Some("SQLite"),
        )])),
        "request-question-long" => answered(answered_questions(vec![
            settled_question(
                "r-why",
                &[(
                    "What should the worker do when the store is locked by another process?",
                    Some(LONG_ANSWER),
                )],
                Some(LONG_ANSWER),
            ),
            settled_question(
                "r-path",
                &[("Where is the journal kept?", Some(LONG_WORD))],
                Some(LONG_WORD),
            ),
            settled_question(
                "r-notes",
                &[("Anything else the store should hold?", Some(&LONG_ANSWER.repeat(3)))],
                Some("Kept"),
            ),
        ])),
        "request-question-several" => answered(answered_questions(vec![settled_question(
            "r-setup",
            &[
                ("Which storage backend should hold background jobs?", Some("SQLite")),
                (
                    "Which safeguards should be enabled by default?",
                    Some("Retry backoff, Dead-letter log"),
                ),
                (
                    "What should the journal file be called?",
                    Some("worker-journal.db, beside the config file"),
                ),
            ],
            Some("Storage: SQLite; Safeguards: Retry backoff, Dead-letter log"),
        )])),
        "request-question-skipped" => answered(answered_questions(vec![
            settled_question(
                "r-skip",
                &[("Should finished jobs be kept for a week?", None)],
                Some("no"),
            ),
            Request {
                state: RequestState::Withdrawn,
                ..settled_question("r-gone", &[("Which queue should retries use?", None)], None)
            },
            settled_question(
                "r-earlier",
                &[("Which store?", None), ("Which checks?", None)],
                Some("Storage: SQLite; Checks: Clippy, Tests"),
            ),
        ])),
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
                    secret: None,
                    choice: None,
                    note: None,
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
        "picker-move" => Scene {
            events: {
                use crowbar_protocol::lever::{
                    DEFAULT_OPENCODE_PROGRAM, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind,
                    InstanceModelsConfig, InstanceState, InstancesSnapshot,
                };
                let mut thread = moved_thread();
                thread.turns.truncate(1);
                thread.moves.clear();
                thread.pending_move = None;
                thread.instance = Some("claude-code".into());
                thread.session_instance = Some("claude-code".into());
                thread.harness_name = Some("Claude Code".into());
                thread.model = Some("claude-sonnet-4-6".into());
                thread.effort = Some("medium".into());
                thread.mode = Some("accept-edits".into());
                let list = threads_with_move(&thread);
                vec![
                    connected(Some(thread)),
                    home(),
                    list,
                    AgentEvent::Instances(InstancesSnapshot {
                        copy_retention: Default::default(),
                        project_delegation: vec![],
                        delegation: Default::default(),
                        instances: vec![
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "claude-code".into(),
                                    kind: HarnessKind::ClaudeCode,
                                    name: "Claude Code".into(),
                                    accent: "#D97757".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/claude".into(),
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
                                    id: "opencode".into(),
                                    kind: HarnessKind::OpenCode,
                                    name: "OpenCode".into(),
                                    accent: "#49D7E8".into(),
                                    enabled: true,
                                    program: DEFAULT_OPENCODE_PROGRAM.into(),
                                    config_dir: None,
                                    args: vec!["acp".into()],
                                    env: Default::default(),
                                    sensitive_env: Vec::new(),
                                    free_hosted_models: true,
                                    background_compaction: None,
                                    prompt_suggestions: true,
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
                        ],
                        new_thread: Default::default(),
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
                        ],
                        default_model: Some("claude-sonnet-4-6".into()),
                        free_hosted_models: false,
                        access_source: None,
                        requires_mode: false,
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
                        instance: Some("opencode".into()),
                        supported: true,
                        models: vec![
                            model("zen/big-pickle", "Big Pickle", "zen", "OpenCode Zen"),
                            model("anthropic/claude-opus-5-5", "Claude Opus 5.5", "anthropic", "Anthropic"),
                            model(
                                "anthropic/claude-sonnet-5-5",
                                "Claude Sonnet 5.5",
                                "anthropic",
                                "Anthropic",
                            ),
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
                    }),
                ]
            },
            then: vec![Then::Picker, Then::PickHarness("opencode")],
        },
        "thread-moved" => Scene {
            events: {
                use crowbar_protocol::lever::{
                    HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
                    InstancesSnapshot,
                };
                let inst = |id: &str, kind, name: &str, accent: &str| HarnessInstanceStatus {
                    config: HarnessInstanceConfig {
                        id: id.into(),
                        kind,
                        name: name.into(),
                        accent: accent.into(),
                        enabled: true,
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
                    state: InstanceState::SignedIn,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: false,
                };
                let thread = moved_thread();
                let list = threads_with_move(&thread);
                vec![
                    connected(Some(thread)),
                    home(),
                    list,
                    AgentEvent::Instances(InstancesSnapshot {
                        copy_retention: Default::default(),
                        project_delegation: vec![],
                        delegation: Default::default(),
                        instances: vec![
                            inst("opencode", HarnessKind::OpenCode, "OpenCode", "#49D7E8"),
                            inst("claude-code", HarnessKind::ClaudeCode, "Claude Code", "#D97757"),
                            inst("claude-work", HarnessKind::ClaudeCode, "Claude Work", "#8B7CF6"),
                        ],
                        new_thread: Default::default(),
                        last_pick: Default::default(),
                        titles: Default::default(),
                        settings_path: None,
                        settings_error: None,
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("claude-code".into()),
                        supported: true,
                        models: vec![model(
                            "claude-sonnet-4-6",
                            "Claude Sonnet 4.6",
                            "anthropic",
                            "Anthropic",
                        )],
                        default_model: Some("claude-sonnet-4-6".into()),
                        free_hosted_models: false,
                        access_source: None,
                        requires_mode: false,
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
                        instance: Some("opencode".into()),
                        supported: true,
                        models: vec![model(
                            "anthropic/claude-opus-5-5",
                            "Claude Opus 5.5",
                            "anthropic",
                            "Anthropic",
                        )],
                        default_model: Some("anthropic/claude-opus-5-5".into()),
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
                    }),
                    AgentEvent::Offer(Offer {
                        instance: Some("claude-work".into()),
                        supported: true,
                        models: vec![model("claude-opus-4-7", "Claude Opus 4.7", "anthropic", "Anthropic")],
                        default_model: Some("claude-opus-4-7".into()),
                        free_hosted_models: false,
                        access_source: None,
                        requires_mode: false,
                        modes: ["ask-first", "accept-edits", "auto", "plan", "full-access"]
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
            then: Vec::new(),
        },
        "thread-instance-off" => Scene {
            events: {
                let mut thread = settled();
                thread.thread = "t-off".into();
                thread.title = "Audit the nested compositor build".into();
                thread.instance = Some("claude-work".into());
                thread.session_instance = Some("claude-work".into());
                thread.harness_name = Some("Claude Work".into());
                thread.model = Some("claude-opus-5-5".into());
                with(thread)
            },
            then: Vec::new(),
        },
        "thread-instance-removed" => Scene {
            events: {
                let mut thread = settled();
                thread.thread = "t-trip".into();
                thread.title = "Plan the October trip".into();
                thread.cwd = "/home/crowbar/Projects/trip-planner".into();
                thread.instance = Some("gemini".into());
                thread.session_instance = Some("gemini".into());
                thread.harness_name = Some("Gemini CLI".into());
                thread.model = Some("gemini-4-neon".into());
                with(thread)
            },
            then: Vec::new(),
        },
        "thread-no-harness" => Scene {
            events: {
                use crowbar_protocol::lever::{
                    HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
                    InstancesSnapshot,
                };
                let thread = settled();
                vec![
                    AgentEvent::Connected {
                        status: StatusInfo {
                            harness_started: false,
                            harnesses: Vec::new(),
                            harness_ids: Vec::new(),
                            sign_in: Default::default(),
                            free_hosted_models: false,
                            models_chosen: false,
                            ..status(false)
                        },
                        resumed: Some(Box::new(thread)),
                        preserved_thread: None,
                        resume_error: None,
                    },
                    home(),
                    threads("done"),
                    AgentEvent::Instances(InstancesSnapshot {
                        copy_retention: Default::default(),
                        project_delegation: vec![],
                        delegation: Default::default(),
                        instances: vec![HarnessInstanceStatus {
                            config: HarnessInstanceConfig {
                                id: "opencode".into(),
                                kind: HarnessKind::OpenCode,
                                name: "OpenCode".into(),
                                accent: "#49D7E8".into(),
                                enabled: false,
                                program: "opencode".into(),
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
                            builtin: true,
                            installed: true,
                            state: InstanceState::Off,
                            version: None,
                            signed_in_as: None,
                            state_detail: None,
                            sensitive_env_set: Vec::new(),
                            keyring_locked: false,
                        }],
                        new_thread: Default::default(),
                        last_pick: Default::default(),
                        titles: Default::default(),
                        settings_path: None,
                        settings_error: None,
                    }),
                ]
            },
            then: Vec::new(),
        },
        "trouble" => Scene {
            events: with(trouble_thread()),
            then: vec![action(ThreadAction::Subagent("sub-1".into()))],
        },
        "delegates"
        | "delegates-done"
        | "delegates-paired"
        | "delegates-paired-stop"
        | "delegate-paired-decision"
        | "delegate-paired-child"
        | "delegates-failed"
        | "delegates-retrying"
        | "delegates-retry-spent"
        | "delegates-interrupted"
        | "delegates-uncertain"
        | "delegates-repeat-failed"
        | "delegates-repeat-stopped"
        | "delegates-continuing"
        | "delegates-resumed"
        | "delegates-saved"
        | "delegates-return-interrupted"
        | "delegates-stopped"
        | "delegate-child"
        | "delegate-brief"
        | "delegate-brief-whole"
        | "delegate-child-retrying"
        | "delegate-question"
        | "delegate-finding"
        | "delegate-stale"
        | "delegate-proof"
        | "delegate-recheck"
        | "delegate-unknown"
        | "delegates-editing"
        | "delegate-test-editing"
        | "delegate-question-editing"
        | "delegate-approval-editing"
        | "delegate-mode"
        | "delegate-mode-independent"
        | "delegate-mode-refused"
        | "delegate-editing" => delegates(name),
        "delegates-waiting" | "delegates-waiting-held" | "delegates-waiting-message" | "delegates-project-queue" => {
            waiting_delegates(name)
        }
        "subagent-workflow" | "subagent-waiting" | "subagent-reader" | "subagent-message" | "subagent-read-only" => {
            let mut then = vec![Then::AnswerCommands];
            if !matches!(name, "subagent-workflow" | "subagent-waiting") {
                then.push(action(ThreadAction::Subagent("red".into())));
            }
            Scene {
                events: with(super::native::thread(name)),
                then,
            }
        }
        "subagents" => Scene {
            events: with(subagents_thread()),
            then: Vec::new(),
        },
        "subagent-work"
        | "subagent-work-open"
        | "subagent-work-folded"
        | "subagent-prompt"
        | "subagent-prompt-whole" => {
            let prompt = BriefPlace::Prompt {
                subagent: "sub-retry".into(),
                message: 0,
            };
            let mut then = vec![ThreadAction::Subagent("sub-retry".into())];
            match name {
                "subagent-work-open" => then.extend([
                    ThreadAction::WorkBurst("burst:sw-1".into()),
                    ThreadAction::Act("sw-3".into()),
                    ThreadAction::Act("sw-7".into()),
                ]),
                "subagent-work-folded" => then.push(ThreadAction::ToggleSubagentFooter("sub-retry".into())),
                "subagent-prompt" => then.push(ThreadAction::Brief(prompt)),
                "subagent-prompt-whole" => {
                    then.extend([ThreadAction::Brief(prompt.clone()), ThreadAction::BriefWhole(prompt)]);
                }
                _ => {}
            }
            Scene {
                events: with(subagent_work_thread()),
                then: then.into_iter().map(action).collect(),
            }
        }
        "subagents-open" => Scene {
            events: with(subagents_thread()),
            then: vec![action(ThreadAction::Subagent("sub-1".into()))],
        },
        "failed-limit" | "failed-limit-held" | "failed-limit-jobs" => {
            let reset = unix_now() + 7200;
            let mut thread = trouble_thread();
            thread.turns.truncate(1);
            thread.working = false;
            thread.instance = Some("claude-code".into());
            thread.session_instance.clone_from(&thread.instance);
            thread.harness_name = Some("Claude Code".into());
            let turn = &mut thread.turns[0];
            turn.state = TurnState::Failed("You’ve reached your session limit.".into());
            turn.failure = Some(crowbar_protocol::lever::TurnFailure {
                cause: crowbar_protocol::lever::FailureCause::UsageLimit,
                resets_at: Some(reset),
                instance: thread.instance.clone(),
                harness: "Claude Code".into(),
                offers_sign_in: false,
            });
            let mut events = with(thread);
            for event in &mut events {
                if let AgentEvent::Threads { threads, .. } = event
                    && let Some(row) = threads.iter_mut().find(|row| row.thread == "t-backup")
                {
                    *row = on(row.clone(), "claude-code", "Claude Code", "anthropic/claude-sonnet-5-5");
                }
            }
            if let AgentEvent::Offer(mut models) = offer() {
                models.instance = Some("opencode".into());
                events.push(AgentEvent::Offer(models));
            }
            if name == "failed-limit-held" {
                let mut held = wait("w-held", "time", "Retry", false, Some("stop"), Some(reset), 0);
                held.thread = "t-backup".into();
                held.retry_turn = Some(1);
                held.note = Some("Send the unanswered message from turn 1 again once.".into());
                events.push(AgentEvent::Waits(vec![held]));
            } else if name == "failed-limit-jobs" {
                let mut jobs = wait(
                    "w-jobs",
                    "session",
                    "Check the backup",
                    true,
                    None,
                    Some(unix_now() + 300),
                    0,
                );
                jobs.thread = "t-backup".into();
                jobs.jobs.push(crowbar_protocol::lever::WaitJob {
                    label: "Every five minutes".into(),
                    next: jobs.next,
                    ends: None,
                });
                events.push(AgentEvent::Waits(vec![jobs]));
            }
            Scene {
                events,
                then: Vec::new(),
            }
        }
        "failed" | "failed-ask" | "failed-queued" | "failed-sign-in" => Scene {
            events: {
                let mut thread = trouble_thread();
                thread.turns.truncate(1);
                thread.working = false;
                if name == "failed-sign-in" {
                    needs_sign_in(&mut thread.turns[0]);
                } else if name == "failed-queued" {
                    holds_messages(&mut thread.turns[0]);
                }
                with(thread)
            },
            then: if name == "failed-ask" {
                vec![action(ThreadAction::AskRetry(1))]
            } else {
                Vec::new()
            },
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
        "project-actions" | "action-review" | "action-running" | "action-failed" | "action-notice" => {
            let mut events = project_list(false);
            events.push(AgentEvent::Resumed(chrome_thread()));
            let (saved, running, failed) = project_actions();
            let mut then = vec![Then::SavedActions(saved.clone())];
            let run = if name == "action-failed" { failed } else { running };
            if !matches!(name, "project-actions" | "action-review") {
                then.push(Then::Event(Box::new(AgentEvent::ProjectScript(Box::new(run)))));
            }
            then.push(action(match name {
                "project-actions" => ThreadAction::InspectProject("book".into()),
                "action-review" => ThreadAction::ReviewAction {
                    action: saved[0].clone(),
                    copy: None,
                },
                "action-notice" => ThreadAction::List,
                _ => ThreadAction::ViewRun(1),
            }));
            Scene { events, then }
        }
        "project-clone" | "project-clone-parent" => Scene {
            events: with(settled()),
            then: [
                Then::Event(Box::new(AgentEvent::Projects(vec![], vec![], Some(HOME.to_owned())))),
                action(ThreadAction::AddProject),
                action(ThreadAction::CloneProject),
                Then::CloneRemote("https://example.org/team/field-notes.git"),
            ]
            .into_iter()
            .chain(
                [Then::BrowseParent, Then::Event(Box::new(dirs()))]
                    .into_iter()
                    .filter(|_| name == "project-clone-parent"),
            )
            .collect(),
        },
        "delete" => Scene {
            events: with(settled()),
            then: vec![action(ThreadAction::AskDelete)],
        },
        "closing" | "closing-many" | "closing-list" | "closing-paused" => {
            let thread = settled();
            let id = thread.thread.clone();
            let mut events = with(thread);
            for event in &mut events {
                if let AgentEvent::Threads { threads, .. } = event
                    && let Some(row) = threads.iter_mut().find(|row| row.thread == id)
                {
                    row.closing = Some(Box::new(closing(name == "closing-many", name == "closing-paused")));
                }
            }
            Scene {
                events,
                then: (name == "closing-list")
                    .then(|| action(ThreadAction::List))
                    .into_iter()
                    .collect(),
            }
        }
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
            then: vec![action(ThreadAction::Waits)],
        },
        "waits" | "waits-list" | "waits-folded" | "waits-one" => Scene {
            events: vec![
                connected(Some(waits_thread())),
                home(),
                instances(),
                threads_with_site("done"),
                offer(),
                efforts(),
                commands("t-site"),
                if name == "waits-one" {
                    AgentEvent::Waits(vec![backup_wait()])
                } else {
                    waits()
                },
            ],
            then: match name {
                "waits-list" => vec![action(ThreadAction::List)],
                "waits" => vec![action(ThreadAction::Waits)],
                _ => Vec::new(),
            },
        },
        _ => Scene {
            events: with(long_thread()),
            then: vec![action(ThreadAction::WorkBurst("burst:a1".into()))],
        },
    }
}

fn shared(thread: &str, title: &str) -> crowbar_protocol::lever::TaskOverlap {
    crowbar_protocol::lever::TaskOverlap {
        thread: thread.into(),
        title: Some(title.into()),
        evidence: crowbar_protocol::lever::OverlapEvidence::Reported,
        files: vec!["worker/store.rs".into()],
        count: 1,
    }
}

const WORK_CARD: &str = "\
OpenCode · anthropic/claude-sonnet-5-5 · high
/home/crowbar/checkouts/tide
Access: Ask first
Asks before commands and edits unless already allowed.

Save the retry count with the job in worker/store.py so a restart can’t reset it. Run the recovery tests when you finish and say what changed.

Done when: A job that failed twice gets one more attempt after a restart.

Expected to change: worker/store.py, tests/test_recovery.py";

const GROUP_CARD: &str = "\
They can exchange messages with each other and this thread.

1. OpenCode · anthropic/claude-sonnet-5-5 · high
/home/crowbar/checkouts/tide
Access: Ask first
Asks before commands and edits unless already allowed.

Save the retry count with the job in worker/store.py so a restart can’t reset it.

Expected to change: worker/store.py

2. Codex · gpt-5.4 · high
/home/crowbar/checkouts/tide
Access: Read-only commands
Can read files and run commands offline. The project stays read-only.
Lever can’t match this harness to the parent’s access, so this delegate can only read.

Read worker/retry.py and say what a restart does to a job that has already failed twice. Leave the project alone.";

fn delegates(name: &str) -> Scene {
    use crowbar_protocol::lever::{
        DelegateAccess, RecoveryAction, RecoveryState, RetryState, StartFailure, TaskChanges, TaskChild, TaskParent,
        TaskRecovery, TaskRetry, TaskState, TaskSummary,
    };
    let cwd = "/home/crowbar/checkouts/tide";
    let choosing_mode = name.starts_with("delegate-mode");
    let approval = name == "delegate-approval-editing";
    let editing_ask = name == "delegate-question-editing" || approval;
    let work = name.ends_with("-editing") || choosing_mode;
    let title = if work {
        "Fix the retry limit"
    } else {
        "Check the retry limit"
    };
    let evidence = matches!(
        name,
        "delegate-finding" | "delegate-stale" | "delegate-proof" | "delegate-recheck" | "delegate-unknown"
    );
    let done = name == "delegates-done" || evidence || choosing_mode;
    let failed = name == "delegates-failed";
    let closed_repeat = matches!(name, "delegates-repeat-failed" | "delegates-repeat-stopped");
    let retrying = matches!(name, "delegates-retrying" | "delegate-child-retrying");
    let spent = name == "delegates-retry-spent";
    let now = unix_now();
    let assigned_ago = if retrying {
        12
    } else if done || failed || name.starts_with("delegates-") {
        120
    } else {
        80
    };
    let mut threads = vec![summary(
        "parent",
        title,
        cwd,
        "done",
        if done { 3 } else { assigned_ago - 5 },
        0,
    )];
    let mut ask = turn(
        2,
        if work {
            "Fix the retry limit before we ship. Add a test for a restart too."
        } else {
            "Check the retry limit before we ship. Look at recovery and test coverage too."
        },
        if name == "delegate-paired-decision" {
            "I asked Desk to check the restart test. A decision is waiting there."
        } else if work {
            "I gave the fix and the test to separate threads. I’ll check their changes together when they finish."
        } else {
            "I split this into three checks. I’ll bring the findings together here when everyone finishes."
        },
        TurnState::Done,
        (assigned_ago + 6, assigned_ago - 5),
    );
    let mut front = None;
    let mut failure = None;
    for (position, (id, purpose, secs)) in [
        ("limit", "Check the attempt limit", 21),
        (
            "restart",
            if work {
                "Save the retry count"
            } else {
                "Trace restart recovery"
            },
            94,
        ),
        (
            "tests",
            if work {
                "Add a restart test"
            } else if failed {
                "Check test coverage for jobs that restart during a network outage"
            } else {
                "Check test coverage"
            },
            109,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if name == "delegate-paired-child" && id != "restart" || name == "delegate-paired-decision" && id != "tests" {
            continue;
        }
        let (instance, harness, model) = if id == "limit" {
            ("claude-code", "Claude Code", "Claude Opus 5.5")
        } else {
            ("opencode", "OpenCode", "anthropic/claude-sonnet-5-5")
        };
        let recovery = match (name, id) {
            ("delegates-interrupted" | "delegates-uncertain" | "delegates-continuing", "limit")
            | ("delegates-continuing", "restart")
            | ("delegates-saved", _) => Some(RecoveryState::Held),
            ("delegates-uncertain", "tests") => Some(RecoveryState::Uncertain),
            _ if closed_repeat => Some(RecoveryState::Claimed { turn: 3 }),
            ("delegates-interrupted" | "delegates-uncertain" | "delegates-continuing", _) => {
                Some(RecoveryState::Unsent)
            }
            ("delegates-resumed", _) => Some(RecoveryState::Resumed),
            ("delegates-return-interrupted", _) => Some(RecoveryState::ReturnInterrupted { turn: 3 }),
            ("delegates-stopped", _) => Some(RecoveryState::Suppressed),
            _ => None,
        };
        let status = if retrying {
            if id == "limit" { "done" } else { "working" }
        } else if spent {
            if id == "restart" { "failed" } else { "done" }
        } else if done || id == "limit" || matches!(name, "delegates-saved" | "delegates-return-interrupted") {
            "done"
        } else if matches!(recovery, Some(RecoveryState::Unsent | RecoveryState::Uncertain)) {
            "interrupted"
        } else if name == "delegates-stopped" || name == "delegates-repeat-stopped" && id == "tests" {
            "stopped"
        } else if closed_repeat {
            "failed"
        } else if failed {
            if id == "tests" { "failed" } else { "stopped" }
        } else if id == "tests" && (!work || editing_ask) {
            "waiting"
        } else {
            "working"
        };
        let access = if id == "limit" {
            DelegateAccess::CommandsWithScratch
        } else if work {
            DelegateAccess::Parent
        } else {
            DelegateAccess::FilesOnly
        };
        let parent = TaskParent {
            system_copy: None,
            fleet: (name == "delegate-paired-child").then(paired::source),
            access,
            mode: String::new(),
            independent: name == "delegate-mode-independent" && id == "restart",
            thread: "parent".into(),
            task: id.into(),
            group: "retry".into(),
            turn: 2,
            activity: None,
        };
        let mut row = on(
            summary(id, purpose, cwd, status, assigned_ago, 0),
            instance,
            harness,
            model,
        );
        row.parent = Some(Box::new(parent.clone()));
        row.mode = Some(
            if access.limited() {
                "read-only+never"
            } else if name == "delegate-mode-refused"
                || approval && id == "tests"
                || matches!(name, "delegates-editing" | "delegate-mode-independent") && id == "restart"
            {
                "ask-first"
            } else {
                "full-access"
            }
            .into(),
        );
        row.effort = Some("high".into());
        row.working |= row.waiting;
        let deleted = name == "delegates-repeat-stopped" && id == "restart";
        let blocked_repeat = recovery == Some(RecoveryState::Uncertain) || closed_repeat && id != "limit";
        row.turns = if blocked_repeat || row.working && recovery.is_some() {
            2
        } else {
            1
        };
        row.started = now - assigned_ago;
        row.updated = if row.working { now } else { row.started + secs };
        let state = if row.working { TaskState::Working } else { status.into() };
        let retry = match id {
            "restart" if retrying => Some((2, RetryState::Waiting)),
            "tests" if retrying => Some((2, RetryState::Started)),
            "limit" if spent => Some((2, RetryState::Started)),
            "restart" if spent => Some((3, RetryState::Unsent)),
            _ => None,
        }
        .map(|(attempt, state)| TaskRetry {
            attempt,
            limit: 3,
            reason: StartFailure::Exited,
            state,
        });
        let waits = retry.as_ref().is_some_and(|retry| retry.state == RetryState::Waiting);
        let mut task = TaskSummary {
            role: None,
            system_copy: None,
            fleet: parent.fleet.clone(),
            access,
            mode: row.mode.clone().unwrap_or_default(),
            why: (name == "delegates-editing" && id == "restart")
                .then(|| "This child has less access than this thread.".into()),
            copy: None,
            changes: work
                .then(|| match id {
                    "restart" | "tests" if name != "delegates-editing" => TaskChanges {
                        reported: vec!["worker/store.rs".into()],
                        reported_count: 1,
                        ..TaskChanges::default()
                    },
                    "restart" => TaskChanges {
                        reported: vec!["worker/store.rs".into()],
                        reported_count: 3,
                        ..TaskChanges::default()
                    },
                    "tests" => TaskChanges {
                        unattributed: vec!["Cargo.lock".into()],
                        unattributed_count: 1,
                        ..TaskChanges::default()
                    },
                    _ => TaskChanges::default(),
                })
                .filter(|changes| *changes != TaskChanges::default())
                .map(Box::new),
            discussion: None,
            recovery: recovery.map(|state| TaskRecovery {
                return_hold: None,
                revision: 1,
                state,
            }),
            retry,
            waiting: row.waiting,
            delegates: None,
            group_stopped: name == "delegates-stopped",
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: Default::default(),
            independent: parent.independent,
            id: id.into(),
            group: "retry".into(),
            group_purpose: Some(if name == "delegates-continuing" {
                "Check whether the retry limit holds after a restart and a second worker takes over".into()
            } else if work {
                "Retry policy fix".into()
            } else {
                "Retry policy check".into()
            }),
            purpose: Some(purpose.into()),
            turn: 2,
            position: position as u64,
            state,
            instance: instance.into(),
            model: model.into(),
            effort: row.effort.clone(),
            child: (!deleted).then(|| TaskChild {
                thread: id.into(),
                turn: row.turns,
            }),
            started: row.started,
            ended: (!row.working).then_some(row.updated),
            error: match status {
                "failed" if spent => Some(
                    "The harness stopped before it was ready. Open the child thread to check what happened.".into(),
                ),
                "failed" => Some("The harness exited unexpectedly. Check the child thread before trying again.".into()),
                "interrupted" if recovery == Some(RecoveryState::Unsent) => Some(
                    "The task was interrupted before its prompt was sent. No work had started for this assignment."
                        .into(),
                ),
                "interrupted" => {
                    Some("The task was interrupted. Check the child thread for saved work before continuing.".into())
                }
                _ => None,
            },
            progress_turn: (blocked_repeat && id == "tests").then_some(1),
            prompt_may_have_been_sent: (blocked_repeat || status == "interrupted").then_some(blocked_repeat),
            activity: match recovery {
                _ if blocked_repeat && id == "tests" => Some("Running the restart tests".into()),
                _ if waits => None,
                _ if row.waiting && approval => Some("Waiting for permission".into()),
                _ if row.waiting => Some("Waiting on scope clarification".into()),
                Some(_) if row.working => Some("cargo test --test restart".into()),
                _ if row.working && work => Some("Editing worker/store.rs".into()),
                _ if row.working => Some("Reading worker/retry.rs".into()),
                _ => None,
            },
            excerpt: (status == "done" && !row.working).then(|| {
                match (recovery, id) {
                    (Some(_), "limit") => "The worker stops after the third attempt.",
                    (Some(_), "restart") => "The retry count survives a restart.",
                    (Some(_), _) => "One test covers a restart after the second attempt.",
                    _ => "Looks solid; one edge case noted on restart.",
                }
                .into()
            }),
            at: None,
            seq: None,
            overlaps: match id {
                "restart" if work => vec![shared("tests", "Add a restart test")],
                "tests" if approval => approval_warnings(),
                "tests" if work => vec![shared("restart", "Save the retry count")],
                _ => Vec::new(),
            },
            after: Vec::new(),
            project_limit: None,
            needs: None,
        };
        if matches!(
            name,
            "delegates-paired" | "delegates-paired-stop" | "delegate-paired-decision"
        ) {
            paired::assignment(&mut task, name);
            ask.tasks.push(task);
            continue;
        }
        ask.tasks.push(task);
        if failed && status == "failed" {
            let mut work = turn(
                1,
                "Find gaps in the tests for interrupted retries.",
                "I found a test for a successful retry. I was checking the restart case.",
                TurnState::Failed("The harness exited unexpectedly.".into()),
                (assigned_ago, assigned_ago - secs),
            );
            work.mode.clone_from(&row.mode);
            let mut child = resumed(id, purpose, cwd, vec![work]);
            child.parent = Some(Box::new(parent));
            child.effort.clone_from(&row.effort);
            child.mode.clone_from(&row.mode);
            failure = Some(child);
        } else if ((matches!(
            name,
            "delegate-child"
                | "delegate-paired-child"
                | "delegate-brief"
                | "delegate-brief-whole"
                | "delegate-child-retrying"
                | "delegate-editing"
        ) || evidence
            || choosing_mode)
            && id == "restart")
            || (matches!(
                name,
                "delegate-question"
                    | "delegate-test-editing"
                    | "delegate-question-editing"
                    | "delegate-approval-editing"
            ) && id == "tests")
        {
            let mut work = turn(
                1,
                "Check how a restart affects a job with two failed attempts.",
                "The worker restores the job ID after a restart. I’m checking whether it restores the attempt count too.",
                TurnState::Working,
                (assigned_ago, 0),
            );
            if row.waiting && !editing_ask {
                work.message = "Find gaps in the tests for interrupted retries.".into();
                work.answer =
                    "The tests cover a successful retry and a permanent failure. One case needs a decision.".into();
            } else {
                work.acts = after(
                    &work.answer,
                    vec![
                        act("a1", "read", "worker/retry.py", ActState::Done, None),
                        act("a2", "read", "worker/store.py", ActState::Done, None),
                    ],
                );
                work.answer.push_str("\n\nThe worker saves the next retry time in `next_attempt`. The count stays in memory. A job that has failed twice can get three more attempts after a restart.\n\nI’ll check how the recovery test sets up that job.");
                work.acts.extend(after(
                    &work.answer,
                    vec![act("a3", "read", "tests/test_recovery.py", ActState::Working, None)],
                ));
            }
            if name.starts_with("delegate-brief") {
                work.message = LONG_BRIEF.into();
            }
            if waits {
                work.answer.clear();
                work.acts.clear();
            }
            if name == "delegate-editing" || choosing_mode {
                work = turn(
                    1,
                    "Save the retry count with the job so a restart can’t reset it.",
                    if choosing_mode {
                        "I saved the retry count in `worker/store.rs` beside the next attempt. The recovery test passed."
                    } else {
                        "The count now goes into `worker/store.rs` beside the next attempt. I’m running the recovery test."
                    },
                    if choosing_mode {
                        TurnState::Done
                    } else {
                        TurnState::Working
                    },
                    (assigned_ago, if choosing_mode { assigned_ago - secs } else { 0 }),
                );
                work.acts = after(
                    &work.answer,
                    vec![
                        act("a1", "edit", "worker/store.rs", ActState::Done, None),
                        act(
                            "a2",
                            "command",
                            "cargo test --test recovery",
                            if choosing_mode {
                                ActState::Done
                            } else {
                                ActState::Working
                            },
                            None,
                        ),
                    ],
                );
            }
            if name == "delegate-test-editing" || editing_ask {
                work = turn(
                    1,
                    "Test a restart after the second failed attempt.",
                    "I added a test in `worker/store.rs` that loads a saved job and checks its remaining attempts.",
                    TurnState::Working,
                    (assigned_ago, 0),
                );
                work.acts = after(
                    &work.answer,
                    vec![act("a1", "edit", "worker/store.rs", ActState::Done, None)],
                );
            }
            if row.waiting {
                work.requests.push(if approval {
                    recovery_approval()
                } else {
                    coverage_question(editing_ask)
                });
            }
            if evidence {
                work = turn(
                    1,
                    "Check how a restart affects a job with two failed attempts.",
                    "**A restart resets the retry count.** The worker saves the next retry time in `next_attempt`, but keeps the count in memory. A job that failed twice can get three more attempts.\n\nSave the count with the job and test a restart after the second failure.",
                    TurnState::Done,
                    (assigned_ago, assigned_ago - secs),
                );
                work.acts = after(
                    "",
                    vec![
                        act("a1", "read", "worker/retry.py", ActState::Done, None),
                        act("a2", "read", "worker/store.py", ActState::Done, None),
                        act("a3", "read", "tests/test_recovery.py", ActState::Done, None),
                    ],
                );
            }
            work.mode.clone_from(&row.mode);
            let mut child = resumed(id, purpose, cwd, vec![work]);
            child.parent = Some(Box::new(parent));
            child.effort.clone_from(&row.effort);
            child.mode.clone_from(&row.mode);
            front = Some(child);
        }
        if !deleted {
            threads.push(row);
        }
    }
    threads.extend([
        summary("timeouts", "Measure timeouts in the worker", cwd, "done", 3800, 0),
        summary("deploys", "Check the queue after deploys", cwd, "done", 9250, 0),
        on(
            summary(
                "import",
                "Import yesterday’s jobs",
                "/home/crowbar/checkouts/logbook",
                "done",
                91000,
                0,
            ),
            "claude-code",
            "Claude Code",
            "Claude Opus 5.5",
        ),
    ]);
    let intro = turn(
        1,
        "Summarize the current retry policy.",
        "A job gets three attempts. The worker waits longer after each timeout, then moves the job to the failed queue.",
        TurnState::Done,
        (182, 167),
    );
    if evidence {
        ask.acts = after(
            "",
            vec![
                act("edit-1", "edit", "worker/retry.py", ActState::Done, None),
                act(
                    "test-1",
                    "command",
                    "pytest tests/test_recovery.py",
                    ActState::Done,
                    Some("3 passed"),
                ),
            ],
        );
    }
    let repeat = RecoveryAction::SendAgain { task: "tests".into() }.request("parent", &ask.tasks);
    let mut parent = resumed("parent", title, cwd, vec![intro, ask]);
    if work && name != "delegate-mode-refused" {
        parent.mode = Some("full-access".into());
    }
    if closed_repeat {
        let mut result = turn(
            3,
            "Results for turn 2.",
            "The limit holds in a single run. The restart checks are unfinished. Check the earlier attempts before deciding whether to run them again.",
            TurnState::Done,
            (10, 3),
        );
        result.from_task = true;
        parent.turns.push(result);
    }
    if name == "delegates-return-interrupted" {
        let mut result = turn(
            3,
            "Results for turn 2.",
            "The limit holds in a single run.",
            TurnState::Interrupted,
            (10, 3),
        );
        result.from_task = true;
        parent.turns.push(result);
    }
    if done {
        let mut result = turn(
            3,
            "Results for turn 2.",
            if choosing_mode {
                "The worker now saves the retry count with the job. The recovery test passes after a restart."
            } else {
                "The limit holds in a single run. After a restart, the worker forgets the count and can try three more times. Save the count with the job and test a restart after the second attempt."
            },
            TurnState::Done,
            (10, 3),
        );
        result.from_task = true;
        parent.turns.push(result);
    }
    let mut events = Vec::new();
    let mut then = Vec::new();
    if let Some(child) = failure {
        then.push(Then::ChildHistory {
            parent: Box::new(parent.clone()),
            child: Box::new(child),
        });
    }
    if let Some(child) = front {
        let thread = child.thread.clone();
        events.push(connected(Some(child)));
        events.push(AgentEvent::TaskParent {
            thread,
            parent: Some(Box::new(parent)),
        });
    } else {
        events.push(connected(Some(parent)));
    }
    let mut modes = offer();
    if work && let AgentEvent::Offer(offer) = &mut modes {
        offer.instance = Some("opencode".into());
    }
    events.extend([
        home(),
        instances(),
        AgentEvent::Threads {
            threads,
            finished: true,
        },
        modes,
        efforts(),
    ]);
    if name == "delegate-mode" {
        then.push(Then::AnswerMode);
    }
    if name == "delegate-mode-refused" {
        then.push(Then::Event(Box::new(AgentEvent::Error {
            code: crowbar_protocol::lever::ErrorCode::InvalidMode,
            message: "This child can’t have more access than its parent. Change the parent’s access first or make this thread independent.".into(),
            request: None,
        })));
    }
    if evidence {
        use crowbar_protocol::lever::{DelegateEvidence, EvidenceSource, EvidenceTurn};
        let revision = (name != "delegate-unknown").then(|| "aed1c7d06b0bf184d3b283e0547c4f906fe7a552".to_string());
        let report = AgentEvent::TaskEvidence {
            thread: "restart".into(),
            evidence: Some(Box::new(DelegateEvidence {
                task: "restart".into(),
                return_turn: Some(3),
                outcome: TaskState::Done,
                checked: Some(now),
                revision: revision.clone(),
                folder: None,
                assigned: EvidenceTurn {
                    turn: 1,
                    answer_bytes: 260,
                    source: Some(EvidenceSource {
                        access: "read-only+never".into(),
                        observed: now - assigned_ago,
                        revision,
                        entries: Some(126),
                        folder_changed: Some(!matches!(name, "delegate-finding" | "delegate-unknown")),
                        settings_changed: Some(false),
                    }),
                },
                latest: None,
            })),
        };
        events.push(report.clone());
        let mut then = vec![Then::Event(Box::new(report.clone()))];
        if matches!(name, "delegate-proof" | "delegate-recheck") {
            then.push(Then::Intent(AgentIntent::Action(ThreadAction::TaskDetails(
                "restart".into(),
            ))));
            then.push(Then::Event(Box::new(report)));
        }
        if name == "delegate-recheck" {
            then.push(Then::Intent(AgentIntent::Action(ThreadAction::DraftRecheck(
                "restart".into(),
            ))));
        }
        return Scene { events, then };
    }
    if name.starts_with("delegate-brief") {
        then.push(Then::Intent(AgentIntent::Action(ThreadAction::Brief(
            BriefPlace::Turn(1),
        ))));
        if name == "delegate-brief-whole" {
            then.push(Then::Intent(AgentIntent::Action(ThreadAction::BriefWhole(
                BriefPlace::Turn(1),
            ))));
        }
    }
    if matches!(name, "delegate-question" | "delegate-question-editing") {
        then.push(Then::Draft("Restart after the second attempt"));
    }
    if let Some(request) = repeat {
        then.push(Then::Intent(AgentIntent::Action(ThreadAction::AskRepeat(request))));
    }
    Scene { events, then }
}

fn waiting_delegates(name: &str) -> Scene {
    use crowbar_protocol::lever::{
        DelegateAccess, RecoveryState, StartNeed, TaskChild, TaskParent, TaskPrerequisite, TaskRecovery, TaskState,
        TaskSummary,
    };
    let held = name == "delegates-waiting-held";
    let writes = name == "delegates-waiting-message";
    let queued = name == "delegates-project-queue";
    let cwd = "/home/crowbar/checkouts/tide";
    let now = unix_now();
    let mut threads = vec![on(
        summary("parent", "Fix the retry limit", cwd, "done", 75, 0),
        "claude-code",
        "Claude Code",
        "Claude Opus 5.5",
    )];
    let mut task = |id: &str, turn: u64, position: u64, state: TaskState, after: Vec<TaskPrerequisite>| {
        let (purpose, limited) = match id {
            "count" => ("Reproduce the lost count", false),
            "fix" => ("Save the count with the job", false),
            "settings" => ("List the retry settings", true),
            "limit" => ("Check the attempt limit", true),
            "restart" => ("Trace restart recovery", true),
            _ => ("Write the summary", false),
        };
        let access = if limited {
            DelegateAccess::CommandsWithScratch
        } else {
            DelegateAccess::Parent
        };
        let started = now - if turn == 1 { 600 } else { 80 };
        let begun = after.is_empty();
        let recovery = (turn == 2 && (held || writes && begun)).then_some(TaskRecovery {
            return_hold: None,
            revision: u64::from(held),
            state: if held && id == "restart" {
                RecoveryState::Unsent
            } else {
                RecoveryState::Held
            },
        });
        let mut row = on(
            summary(id, purpose, cwd, state.as_str(), now - started, 0),
            "claude-code",
            "Claude Code",
            "Claude Opus 5.5",
        );
        let group = if turn == 1 { "recovery" } else { "retry" };
        row.parent = Some(Box::new(TaskParent {
            system_copy: None,
            fleet: None,
            access,
            mode: String::new(),
            independent: false,
            thread: "parent".into(),
            task: id.into(),
            group: group.into(),
            turn,
            activity: None,
        }));
        row.mode = Some(if limited { "read-only+never" } else { "full-access" }.into());
        row.effort = Some("high".into());
        if begun {
            threads.push(row.clone());
        }
        TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access,
            mode: row.mode.unwrap_or_default(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            recovery,
            retry: None,
            waiting: false,
            delegates: None,
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: if writes {
                crowbar_protocol::lever::TaskReport::Each
            } else {
                crowbar_protocol::lever::TaskReport::Group
            },
            independent: false,
            id: id.into(),
            group: group.into(),
            group_purpose: Some(
                if turn == 1 {
                    "Restart recovery"
                } else {
                    "Retry policy check"
                }
                .into(),
            ),
            purpose: Some(purpose.into()),
            turn,
            position,
            instance: "claude-code".into(),
            model: "Claude Opus 5.5".into(),
            effort: row.effort,
            child: begun.then(|| TaskChild {
                thread: id.into(),
                turn: 1,
            }),
            started,
            ended: (!state.is_active()).then_some(started + 40),
            error: match (id, &state) {
                ("count", _) => {
                    Some("The harness exited unexpectedly. Check the child thread before trying again.".into())
                }
                ("fix", _) => Some("This task waited for “Reproduce the lost count”, which failed.".into()),
                (_, TaskState::Interrupted) => Some(
                    "The task was interrupted before its prompt was sent. No work had started for this assignment."
                        .into(),
                ),
                _ => None,
            },
            activity: (state == TaskState::Working).then(|| "Reading worker/retry.py".into()),
            progress_turn: None,
            prompt_may_have_been_sent: (state == TaskState::Interrupted).then_some(false),
            excerpt: match id {
                "settings" => Some("Two settings control retries: attempts and backoff.".into()),
                "limit" if !queued => Some("The worker stops after the third attempt.".into()),
                "restart" if writes => Some("A restart keeps the count.".into()),
                _ => None,
            },
            at: None,
            seq: None,
            overlaps: Vec::new(),
            project_limit: None,
            needs: (writes && state == TaskState::Starting).then_some(StartNeed::Message),
            after,
            state,
        }
    };
    let before = |id: &str, position: u64, purpose: &str, state: &TaskState| TaskPrerequisite {
        task: id.into(),
        position,
        purpose: Some(purpose.into()),
        state: state.clone(),
    };
    let unfinished = if held {
        TaskState::Interrupted
    } else if writes {
        TaskState::Done
    } else {
        TaskState::Working
    };
    let mut first = turn(
        1,
        "Fix the retry count that a restart loses, and list the retry settings.",
        "I gave out both. The fix starts once the bug is reproduced.",
        TurnState::Done,
        (610, 595),
    );
    first.tasks = vec![
        task("count", 1, 0, TaskState::Failed, Vec::new()),
        task(
            "fix",
            1,
            1,
            TaskState::Failed,
            vec![before("count", 0, "Reproduce the lost count", &TaskState::Failed)],
        ),
        task("settings", 1, 2, TaskState::Done, Vec::new()),
    ];
    let mut second = turn(
        2,
        "Check the retry limit and restart recovery, then write a summary for the team.",
        "Two threads check the code. The summary starts when both have succeeded.",
        TurnState::Done,
        (90, 75),
    );
    second.tasks = vec![
        task(
            "limit",
            2,
            0,
            if queued { TaskState::Working } else { TaskState::Done },
            Vec::new(),
        ),
        task("restart", 2, 1, unfinished.clone(), Vec::new()),
        task(
            "summary",
            2,
            2,
            TaskState::Starting,
            vec![
                before("limit", 0, "Check the attempt limit", &TaskState::Done),
                before("restart", 1, "Trace restart recovery", &unfinished),
            ],
        ),
    ];
    if queued {
        second.answer = "Two threads are checking the code. The summary will start when a project place opens.".into();
        second.tasks[2].after.clear();
        second.tasks[2].project_limit = Some(2);
    }
    let mut parent = resumed("parent", "Fix the retry limit", cwd, vec![first, second]);
    parent.mode = Some("full-access".into());
    let mut settings = instances();
    if queued && let AgentEvent::Instances(snapshot) = &mut settings {
        snapshot.delegation.project_limits.insert("tide".into(), 2);
    }
    let mut events = vec![connected(Some(parent)), home(), settings];
    if queued {
        let project = crowbar_protocol::lever::ProjectSummary {
            id: "tide".into(),
            name: "Tide".into(),
            primary: cwd.into(),
            folders: Vec::new(),
            folder_identities: Default::default(),
            pinned: false,
            archive: None,
            icon: Default::default(),
            start: Default::default(),
        };
        for row in &mut threads {
            row.project = Some(project.id.clone());
        }
        events.push(AgentEvent::Projects(Vec::new(), vec![project], Some(HOME.into())));
    }
    events.extend([
        AgentEvent::Threads {
            threads,
            finished: true,
        },
        offer(),
        efforts(),
    ]);
    Scene {
        events,
        then: Vec::new(),
    }
}

const LONG_ANSWER: &str = "Wait for the lock for up to five seconds, then give up on this pass and try again on \
    the next tick. Never break the lock: the other process may be a second worker that is midway through a job, and \
    taking the file from it would leave that job half written. Log each wait once, with the name of the holder when \
    the store reports it, so that a stuck worker can be found. ";
const LONG_WORD: &str = "/var/lib/background-worker/journals/2026/12/regional-eu-central/worker-0007/\
    session-persistence/segments/000000000000000000000000000000000000000000004711.journal";

fn settled_question(id: &str, questions: &[(&str, Option<&str>)], answer: Option<&str>) -> Request {
    Request {
        secret: None,
        choice: None,
        note: None,
        id: id.into(),
        act: None,
        subagent: None,
        kind: "question".into(),
        title: "Question".into(),
        detail: String::new(),
        path: None,
        answers: vec![RequestAnswer {
            answer: "no".into(),
            name: "Skip".into(),
        }],
        questions: questions
            .iter()
            .enumerate()
            .map(|(index, (prompt, answer))| RequestQuestion {
                id: format!("q-{index}"),
                header: None,
                prompt: (*prompt).into(),
                multi_select: false,
                options: Vec::new(),
                answer: answer.map(str::to_owned),
            })
            .collect(),
        state: RequestState::Answered,
        answer: answer.map(str::to_owned),
        sending: None,
    }
}

fn answered_questions(requests: Vec<Request>) -> ResumedThread {
    let mut t = turn(
        1,
        "Set up session persistence for the background worker.",
        "The store is scaffolded with those choices, and the worker reads them from its config file.",
        TurnState::Done,
        (180, 60),
    );
    t.requests = requests;
    resumed("t-q", "Set up session persistence", HOME, vec![t])
}

fn approval_warnings() -> Vec<crowbar_protocol::lever::TaskOverlap> {
    use crowbar_protocol::lever::{OverlapEvidence, TaskOverlap};
    let editor = shared("restart", "Save the retry count");
    vec![
        editor.clone(),
        TaskOverlap {
            thread: "parent".into(),
            title: None,
            evidence: OverlapEvidence::Unattributed,
            files: vec!["Cargo.lock".into()],
            count: 1,
        },
        TaskOverlap {
            evidence: OverlapEvidence::Expected,
            files: vec!["worker/retry.rs".into()],
            ..editor
        },
    ]
}

fn recovery_approval() -> Request {
    Request {
        secret: None,
        choice: None,
        note: None,
        id: "recovery".into(),
        act: None,
        subagent: None,
        kind: "command".into(),
        title: "Run a command".into(),
        detail: "cargo test --offline --test recovery -- restart_after_timeout restart_after_second_attempt queue_full delayed_reply network_loss worker_handoff interrupted_write stale_lock cancelled_job duplicate_job disk_full power_loss --show-output --test-threads=1".into(),
        path: None,
        answers: answers(),
        questions: Vec::new(),
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    }
}

fn coverage_question(extended: bool) -> Request {
    Request {
        secret: None,
        choice: None,
        note: None,
        id: "coverage".into(),
        act: None,
        subagent: None,
        kind: "question".into(),
        title: "Question".into(),
        detail: "Which failure should I check first?".into(),
        path: None,
        answers: vec![RequestAnswer {
            answer: "no".into(),
            name: "Skip".into(),
        }],
        questions: vec![RequestQuestion {
            id: "part".into(),
            header: Some("Coverage".into()),
            prompt: "Which failure should I check first?".into(),
            multi_select: false,
            options: [
                (
                    "Restart after a timeout",
                    "Check that the retry count survives a restart.",
                ),
                ("Network loss", "Check when the next attempt runs."),
                ("Power loss", "Restart the worker while it saves the count."),
                (
                    "Queue full",
                    "Check what happens when the queue refuses another attempt.",
                ),
                ("Worker handoff", "Transfer a job to a second worker between attempts."),
                ("Disk full", "Run out of space during the second attempt."),
                ("Delayed reply", "Receive a reply after the worker has restarted."),
                (
                    "Duplicate job",
                    "Check that two workers cannot both retry the same job.",
                ),
                ("Cancelled job", "Cancel a retry before the worker restarts."),
            ]
            .into_iter()
            .take(if extended { 9 } else { 2 })
            .map(|(label, description)| RequestQuestionOption {
                id: label.into(),
                label: label.into(),
                description: Some(description.into()),
                preview: None,
            })
            .collect(),
            answer: None,
        }],
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    }
}
