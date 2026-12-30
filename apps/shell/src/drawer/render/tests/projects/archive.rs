use super::*;
use crate::agent::{CommandSender, types::AgentCommand};
use crate::drawer::selection::{SelectionPoint, ThreadSelection};
use crowbar_protocol::lever::ProjectArchivePreview;
use std::sync::mpsc::Receiver;

fn drawer(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, rx) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"t","project":"one","title":"Read the ending","cwd":"/work/Books","turns":1,"state":"done"}
        ]}),
    );
    (view, win, rx)
}

fn labels(win: &mut VisualTestContext, role: Role) -> Vec<String> {
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

#[gpui::test]
fn the_keyboard_opens_a_review_on_cancel_and_can_undo_only_the_confirmed_archive(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    win.simulate_keystrokes("ctrl-l");
    for key in ["enter", "escape", "down enter"] {
        win.simulate_keystrokes("ctrl-l shift-f10");
        assert!(has(win, Role::MenuItem, "Archive project…"));
        assert!(has(win, Role::MenuItem, "Remove project…"));
        win.simulate_keystrokes("down down down down down down down down enter");
        let request = rx
            .try_iter()
            .find_map(|cmd| match cmd {
                AgentCommand::PreviewProjectArchive { project, request } if project == "one" => Some(request),
                AgentCommand::ArchiveProject { .. } => panic!("Archived before review"),
                _ => None,
            })
            .unwrap();
        assert!(has(win, Role::Dialog, "Archive project?"));
        assert!(control_bounds(&view, win, "confirm-project-archive:one").is_none());
        deliver_event(
            &view,
            win,
            AgentEvent::ProjectArchivePreview(Box::new(ProjectArchivePreview {
                project: "one".into(),
                name: "Books".into(),
                primary: "/work/Books".into(),
                revision: "r1".into(),
                threads: 2,
                attached: 1,
                working: 1,
                windows: 4,
                window_names: vec!["Workspace 1: Editor — notes.txt".into()],
                queued: 2,
                requests: 1,
                waits: 1,
                schedules: 1,
                session_jobs: 2,
                reports: 1,
                actions: 1,
                attached_titles: vec!["Map indexes".into()],
                working_titles: vec!["Read the ending".into()],
                request_titles: vec!["Check the glossary".into()],
                wait_names: vec!["Watch for edits".into()],
                schedule_names: vec!["Hourly".into()],
                request: Some(request),
            })),
        );
        let summary = labels(win, Role::Group).join(" ");
        for phrase in [
            "Books",
            "/work/Books",
            "Ask 4 open windows (including Workspace 1: Editor — notes.txt) to close first. If one stays open, nothing is archived.",
            "1 attached thread",
            "1 request",
            "2 queued messages",
            "1 pending report",
            "1 wait",
            "1 schedule",
            "End 2 Claude Code jobs.",
            "Map indexes",
            "Read the ending",
            "Check the glossary",
            "Watch for edits",
            "Hourly",
            "copies",
            "allowances",
        ] {
            assert!(summary.contains(phrase), "{phrase} missing from {summary}");
        }
        assert!(control_bounds(&view, win, "confirm-project-archive:one").is_some());
        win.simulate_keystrokes("pagedown home");
        win.simulate_keystrokes(key);
        if key != "down enter" {
            assert!(!has(win, Role::Dialog, "Archive project?"));
            assert!(
                !rx.try_iter()
                    .any(|cmd| matches!(cmd, AgentCommand::ArchiveProject { .. }))
            );
            continue;
        }
        let request = rx
            .try_iter()
            .find_map(|cmd| match cmd {
                AgentCommand::ArchiveProject {
                    project,
                    revision,
                    request,
                } if project == "one" && revision == "r1" => Some(request),
                _ => None,
            })
            .unwrap();
        deliver_event(
            &view,
            win,
            AgentEvent::ProjectArchived {
                project: "one".into(),
                archive: Some("a1".into()),
                request: Some(request),
            },
        );
        deliver(
            &view,
            win,
            json!({"event":"projects","projects":[],"hidden":[{"id":"one","name":"Books","primary":"/work/Books","archive":"a1"}]}),
        );
        assert!(has(win, Role::Button, "Undo"));
        win.simulate_keystrokes("ctrl-z");
        assert!(rx.try_iter().any(|cmd| matches!(cmd, AgentCommand::RestoreProject { project, archive, .. } if project == "one" && archive == "a1")));
        assert!(!has(win, Role::Button, "Undo"));
    }
}

#[gpui::test]
fn archived_records_have_a_read_only_keyboard_path_separate_from_recover_projects(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[],"hidden":[{"id":"one","name":"Books","primary":"/work/Books","archive":"a1"}]}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"t","project":"one","title":"Read the ending","cwd":"/work/Books","turns":1,"state":"done","archived":true},
            {"thread":"single","title":"Footnotes","cwd":"/work/Notes","turns":1,"state":"done","archived":true}
        ]}),
    );
    win.simulate_keystrokes("ctrl-p");
    assert!(control_bounds(&view, win, "archived").is_some());
    assert!(control_bounds(&view, win, "hidden-projects").is_none());
    win.simulate_keystrokes("up enter");
    assert!(control_bounds(&view, win, "archived-project:one").is_some());
    assert!(control_bounds(&view, win, "archived-thread:single").is_some());
    assert!(control_bounds(&view, win, "archived-thread:t").is_none());
    win.simulate_keystrokes("enter down enter");
    assert!(has(win, Role::Dialog, "Read the ending"));
    assert!(
        rx.try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::Transcript { thread } if thread == "t"))
    );
    deliver_event(
        &view,
        win,
        AgentEvent::Transcript {
            thread: "t".into(),
            markdown: "# Read the ending\n\n**You**\n\nSaved ending\n".into(),
        },
    );
    let shown = view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .map(|s| s.display_text.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(shown, ["You", "Saved ending"]);
    assert!(labels(win, Role::Group).join(" ").contains("Saved ending"));
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let segment = v.quotes.last_frame.borrow().segments[1].clone();
            let at = |offset| SelectionPoint {
                segment: segment.segment_ix,
                offset,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor: at(0),
                head: at(segment.display_text.len()),
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(!v.open_quote_popover_from_selection(w, cx));
        });
    });
    assert!(control_bounds(&view, win, "archived-transcript").is_some());
    assert!(control_bounds(&view, win, "restore-thread:t").is_none());
    win.simulate_keystrokes("escape escape down enter");
    assert!(has(win, Role::Dialog, "Footnotes"));
    win.simulate_keystrokes("enter");
    let mut restored = false;
    for cmd in rx.try_iter() {
        match cmd {
            AgentCommand::RestoreThread(thread) => restored = thread == "single",
            AgentCommand::Select { thread: Some(_) }
            | AgentCommand::Send { .. }
            | AgentCommand::RestoreProject { .. } => panic!("Unexpected {cmd:?}"),
            _ => {}
        }
    }
    assert!(restored);
}

#[gpui::test]
fn finished_is_named_searchable_and_reversible_without_sending_work(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    win.simulate_resize(size(px(360.), px(810.)));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "project-options:one");
    click_drawer_control(&view, win, "thread-menu:focus-project");
    assert!(control_bounds(&view, win, "thread:t").is_some());
    win.simulate_keystrokes("ctrl-l home right down down down shift-f10");
    assert!(
        has(win, Role::MenuItem, "Mark finished"),
        "{:?}",
        labels(win, Role::MenuItem)
    );
    click_drawer_control(&view, win, "thread-menu:finish");
    assert!(
        rx.try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::FinishThread { thread, turns: 1, finished: true } if thread == "t"))
    );
    deliver_event(
        &view,
        win,
        AgentEvent::ThreadFinished {
            thread: "t".into(),
            turns: 1,
            finished: true,
        },
    );
    assert!(has(win, Role::Status, "Thread finished"));
    let names = labels(win, Role::ListItem);
    assert!(
        names
            .iter()
            .any(|name| name.contains("Read the ending") && name.contains("finished")),
        "{names:?}"
    );
    click_drawer_control(&view, win, "filter");
    win.simulate_input("ending");
    assert!(control_bounds(&view, win, "thread:t").is_some());
    win.simulate_keystrokes("ctrl-z");
    assert!(has(win, Role::Button, "Undo"));
    click_drawer_control(&view, win, "undo-organization");
    assert!(
        rx.try_iter().any(
            |cmd| matches!(cmd, AgentCommand::FinishThread { thread, turns: 1, finished: false } if thread == "t")
        )
    );
}

#[gpui::test]
fn a_moved_archive_opens_the_owner_list_without_offering_to_restore_the_thread(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"t","title":"Footnotes","turns":1,"state":"done","archived":true,"moved_away":true}
        ]}),
    );
    win.simulate_keystrokes("ctrl-p up enter");
    assert!(control_bounds(&view, win, "archived-thread:t").is_some());
    assert!(has(
        win,
        Role::Button,
        "Footnotes, Read only · Check move in Paired threads"
    ));
    win.simulate_keystrokes("enter");
    deliver_event(
        &view,
        win,
        AgentEvent::Transcript {
            thread: "t".into(),
            markdown: "# Footnotes\n\nSaved notes".into(),
        },
    );
    assert!(has(win, Role::Dialog, "Footnotes"));
    assert!(control_bounds(&view, win, "restore-thread:t").is_none());
    assert!(control_bounds(&view, win, "paired-threads").is_some());
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Dialog, "Paired threads"));
    let mut listed = false;
    for command in rx.try_iter() {
        match command {
            AgentCommand::PairedThreads { job, .. } => {
                assert!(matches!(
                    *job,
                    crate::agent::types::PairedJob::Call(crowbar_protocol::lever::PairedThreadsRequest::Owners {})
                ));
                listed = true;
            }
            AgentCommand::RestoreThread(_) | AgentCommand::Send { .. } | AgentCommand::Launch(_) => {
                panic!("Unexpected {command:?}")
            }
            _ => (),
        }
    }
    assert!(listed);
}
