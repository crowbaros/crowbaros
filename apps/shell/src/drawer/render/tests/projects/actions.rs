// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::transport::serve_actions;
use crate::agent::types::{ErrorCode, SavedAction};
use crate::events::{self, Event};
use crowbar_protocol::lever::{
    CancelProjectScript, ClientRequest, ProjectCopyLocation, ProjectPage, ProjectScriptRun,
    ProjectScriptStatus as Status, Reply, RunProjectScript,
};
use crowbar_ui::crowbar_theme::typography::TextSize;
use std::{sync::Arc, time::Duration};

const COPY: &str = "/copies/c-one/Books";

fn saved() -> SavedAction {
    let mut action = SavedAction::sample("one", "pdf", "/work/Books");
    action.copies.push(ProjectCopyLocation {
        id: "c-one".into(),
        path: COPY.into(),
        folder: "/work/Books".into(),
        branch: Some("draft-two".into()),
    });
    action
}

fn run(status: Status) -> ProjectScriptRun {
    ProjectScriptRun {
        run_id: "a-one".into(),
        project: "one".into(),
        script_id: "pdf".into(),
        name: "Build PDF".into(),
        command: "make book".into(),
        cwd: "/work/Books".into(),
        thread_id: None,
        setup: false,
        status,
        elapsed_ms: 65_000,
        stdout: "Reading chapter one\n".into(),
        stderr: String::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        stdout_omitted_bytes: 0,
        stderr_omitted_bytes: 0,
        exit_code: None,
        signal: None,
        diagnostic: None,
    }
}

fn failed() -> ProjectScriptRun {
    ProjectScriptRun {
        stderr: "\u{1b}[31mMissing map.png\u{1b}[0m\n".into(),
        exit_code: Some(2),
        diagnostic: Some("The command failed. Check its output before retrying.".into()),
        ..run(Status::Failed)
    }
}

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
    events: events::Receiver,
    _dir: tempfile::TempDir,
}

fn drawer(
    cx: &mut TestAppContext,
    action: SavedAction,
    answers: Vec<Reply>,
) -> (Drawer<'_>, std::thread::JoinHandle<Vec<ClientRequest>>) {
    bind(cx);
    let dir = tempfile::tempdir().unwrap();
    let (sender, service) = serve_actions(&dir.path().join("lever"), answers);
    let model = new_thread_before_inventory(cx);
    let (tx, events) = events::channel();
    model.update(cx, |m, _| {
        m.agent_tx = Some(sender);
        m.tx = tx;
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(600.)));
    win.update(|w, cx| {
        let handle = w.window_handle();
        view.update(cx, |v, cx| v.model.update(cx, |m, _| m.agent_window = Some(handle)));
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
    });
    deliver(&view, win, projects());
    let mut drawer = Drawer {
        view,
        win,
        events,
        _dir: dir,
    };
    drawer.save(action);
    (drawer, service)
}

impl Drawer<'_> {
    fn save(&mut self, action: SavedAction) {
        self.view.update(self.win, |v, cx| {
            v.model.update(cx, |m, _| {
                assert!(m.scripts.receive(Some(vec![Arc::new(action)])));
            });
            cx.notify();
        });
        self.win.run_until_parked();
    }

    fn report(&mut self, run: ProjectScriptRun) {
        self.report_now(run);
        self.settle();
    }

    fn report_now(&mut self, run: ProjectScriptRun) {
        let event = AgentEvent::ProjectScript(Box::new(run));
        self.view.update(self.win, |v, cx| {
            let AgentEvent::ProjectScript(run) = event else { return };
            v.model.update(cx, |m, _| m.scripts.observe(*run));
            cx.notify();
        });
        self.frame();
    }

    fn frame(&mut self) {
        self.win.run_until_parked();
        self.win.update(gpui::Window::simulate_next_frame);
        self.win.run_until_parked();
    }

    fn wait(&mut self, millis: u64) {
        self.win.executor().advance_clock(Duration::from_millis(millis));
        self.frame();
    }

    fn settle(&mut self) {
        self.frame();
        self.wait(500);
    }

    fn enter(&mut self, is_held: bool) {
        self.win.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
            is_held,
            prefer_character_input: false,
        });
    }

    fn click(&mut self, control: &str, click_count: usize) {
        let position = control_bounds(&self.view, self.win, control)
            .unwrap_or_else(|| panic!("Missing {control}"))
            .center();
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        self.win.simulate_event(gpui::MouseDownEvent {
            position,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        self.win.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers,
            button,
            click_count,
        });
    }

    fn view_run(&mut self, key: u64) {
        self.view.update_in(self.win, |v, w, cx| {
            v.action(crate::agent::ThreadAction::ViewRun(key), w, cx);
        });
        self.settle();
    }

    fn resize(&mut self, width: f32, height: f32, text: u8) {
        self.win.simulate_resize(size(px(width), px(height)));
        self.view.update(self.win, |v, cx| {
            v.model.update(cx, |m, _| {
                let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
                catalog.active = crate::theme::embedded(&m.preferences);
                catalog.active.text_size = TextSize::new(text).unwrap();
                m.themes = Some(catalog);
            });
            cx.notify();
        });
        self.settle();
    }

    fn keys(&mut self, keys: &str) {
        self.win.simulate_keystrokes(keys);
        self.settle();
    }

    fn finish(&mut self) {
        loop {
            match self.events.recv_blocking().unwrap() {
                Event::ProjectActionFinished(key, result) => {
                    self.view.update(self.win, |v, cx| {
                        v.model.update(cx, |m, _| m.scripts.finish(key, result));
                        cx.notify();
                    });
                    break self.settle();
                }
                Event::ProjectActionStopFailed(_, message) => panic!("{message}"),
                _ => {}
            }
        }
    }

    fn says(&mut self, words: &str) -> bool {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| {
                [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|text| text.contains(words))
            })
    }

    fn in_view(&mut self, control: &str) {
        let bounds = control_bounds(&self.view, self.win, control).unwrap_or_else(|| panic!("Missing {control}"));
        let viewport = self.win.update(|w, _| w.viewport_size());
        assert!(
            bounds.top() >= px(0.) && bounds.bottom() <= viewport.height && bounds.right() <= viewport.width,
            "{control} at {bounds:?} in {viewport:?}"
        );
    }

    fn command_lines_in_view(&mut self) -> (usize, Vec<bool>) {
        let (card, rows, line) = self.view.update_in(self.win, |v, w, cx| {
            (
                v.project_review_scroll().bounds(),
                v.project_row.scroll.bounds(),
                w.pixel_snap(v.palette(cx).mono.line(18.)),
            )
        });
        let command = self.win.debug_bounds("action-command").unwrap();
        let bottom = card.bottom().min(rows.top());
        let lines = (0..(command.size.height / line).round() as usize)
            .map(|n| command.top() + line * n as f32)
            .map(|top| top >= card.top() - px(0.01) && top + line <= bottom + px(0.01))
            .collect();
        (((bottom - card.top()) / line) as usize, lines)
    }

    fn ends_shown(&mut self) -> [Option<bool>; 2] {
        self.view.update_in(self.win, |v, w, cx| {
            let line = v.palette(cx).mono.line(18.);
            let card = v.project_review_scroll().bounds();
            let screen = gpui::Bounds::new(gpui::Point::default(), w.viewport_size());
            v.project_row.output.shown().map(|shown| {
                let shown = shown.filter(|shown| !shown.text.is_empty())?;
                let at_end = shown.scroll.max_offset().y + shown.scroll.offset().y < px(1.);
                let last = shown.scroll.bounds().bottom();
                let inside = |area: gpui::Bounds<gpui::Pixels>| {
                    area.top() <= last - line + px(0.1) && last <= area.bottom() + px(0.1)
                };
                let whole_line = shown.scroll.bounds().size.height + px(0.1) >= line;
                Some(at_end && whole_line && inside(card) && inside(screen))
            })
        })
    }

    fn focused(&mut self) -> Option<String> {
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        let node = tree.nodes.iter().find(|(id, _)| *id == tree.focus)?;
        node.1.label().map(str::to_owned)
    }

    fn tab_to(&mut self, control: &str) {
        for _ in 0..12 {
            self.keys("tab");
            if self.focused().as_deref() == Some(control) {
                return;
            }
        }
        panic!("Tab never reached {control}");
    }

    fn output_lines(&mut self) -> [f32; 2] {
        self.view.read_with(self.win, |v, cx| {
            let line = v.palette(cx).mono.line(18.);
            v.project_row
                .output
                .shown()
                .map(|shown| shown.map_or(0., |shown| shown.scroll.bounds().size.height / line))
        })
    }

    fn output_offset(&mut self, stream: usize) -> gpui::Pixels {
        self.view.read_with(self.win, |v, _| {
            v.project_row.output.shown()[stream].as_ref().unwrap().scroll.offset().y
        })
    }

    fn wheel_over(&mut self, stream: usize, down: f32) {
        let area = self.view.read_with(self.win, |v, _| {
            let card = v.project_review_scroll().bounds();
            let shown = v.project_row.output.shown()[stream].as_ref().unwrap().scroll.bounds();
            shown.intersect(&card)
        });
        self.win.simulate_event(gpui::ScrollEvent {
            position: area.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-down))),
            ..Default::default()
        });
        self.frame();
    }

    fn latest(&mut self) -> u64 {
        self.view.read_with(self.win, |v, cx| {
            v.model.read(cx).scripts.runs.last().map_or(0, |entry| entry.key)
        })
    }

    fn runs(&mut self) -> usize {
        self.view
            .read_with(self.win, |v, cx| v.model.read(cx).scripts.runs.len())
    }
}

fn request(copy: Option<&str>) -> ClientRequest {
    ClientRequest::RunProjectScript(RunProjectScript {
        project: "one".into(),
        script_id: "pdf".into(),
        expected_revision: Some("current".into()),
        thread_id: None,
        copy_path: copy.map(str::to_owned),
        setup: false,
    })
}

#[gpui::test]
fn the_keyboard_reviews_and_runs_an_action_from_the_project_menu_and_reads_why_it_failed(cx: &mut TestAppContext) {
    let (mut d, service) = drawer(cx, saved(), vec![Reply::ProjectScript(Box::new(failed()))]);
    d.keys("ctrl-l shift-f10");
    assert!(has(d.win, Role::MenuItem, "Actions…"));
    d.keys("down enter");
    assert!(has(d.win, Role::Dialog, "Books"));
    assert_eq!(d.runs(), 0);
    d.keys("enter");
    assert!(has(d.win, Role::Dialog, "Run Build PDF?"));
    assert!(d.says("Project · Book\nFolder · /work/Books\nCommand · make book"));
    assert_eq!(d.runs(), 0);
    d.keys("enter");
    assert!(has(d.win, Role::Dialog, "Build PDF"));
    assert!(has(d.win, Role::Status, "Starting"));
    assert_eq!(service.join().unwrap(), [request(None)]);
    d.report(run(Status::Running));
    assert!(has(d.win, Role::Status, "Running · 1m 05s"));
    assert!(has(d.win, Role::Log, "Output · Not saved"));
    assert!(d.says("Reading chapter one"));
    d.in_view("stop-action:1");
    d.finish();
    assert!(has(d.win, Role::Status, "Failed · 1m 05s · Exit code 2"));
    assert!(has(d.win, Role::Log, "Error output · Not saved"));
    assert!(d.says("Missing map.png"));
    assert!(has(
        d.win,
        Role::Alert,
        "The command failed. Check its output before retrying."
    ));
    assert!(control_bounds(&d.view, d.win, "stop-action:1").is_none());
    d.keys("enter");
    assert!(has(d.win, Role::Dialog, "Run Build PDF?"));
    assert_eq!(d.runs(), 1);
}

#[gpui::test]
fn a_run_the_agent_started_stays_in_its_thread_after_the_drawer_reopens_and_stops_by_its_id(cx: &mut TestAppContext) {
    let (mut d, service) = drawer(cx, saved(), vec![Reply::Ok]);
    deliver(&d.view, d.win, json!({"reply":"sent","thread":"t","turn":1}));
    deliver(
        &d.view,
        d.win,
        json!({"event":"threads","threads":[
            {"thread":"t","project":"one","title":"Read the ending","cwd":"/work/Books","turns":1,"state":"working"}
        ]}),
    );
    deliver(
        &d.view,
        d.win,
        json!({"reply":"resumed","thread":"t","cwd":"/work/Books","turns":[
            {"turn":1,"state":"working","message":"Build the book"}
        ]}),
    );
    let mut other = run(Status::Running);
    other.run_id = "a-other".into();
    other.thread_id = Some("elsewhere".into());
    d.report(other);
    assert!(!d.says("Build PDF · Running"));
    let mut mine = run(Status::Running);
    mine.thread_id = Some("t".into());
    d.report(mine.clone());
    assert!(has(d.win, Role::Status, "Build PDF · Running"));

    let model = d.view.read_with(d.win, |v, _| v.model.clone());
    d.view = d.win.update(|w, cx| {
        w.replace_root(cx, |_, cx| {
            AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx)
        })
    });
    d.settle();
    assert!(has(d.win, Role::Status, "Build PDF · Running"));
    assert_eq!(d.runs(), 2);
    click_drawer_control(&d.view, d.win, "action-run:2");
    d.settle();
    assert!(d.says("Thread · Read the ending"));
    d.keys("enter");
    assert_eq!(
        service.join().unwrap(),
        [ClientRequest::CancelProjectScript(CancelProjectScript {
            run_id: "a-one".into()
        })]
    );
    assert!(has(d.win, Role::Status, "Stopping · 1m 05s"));
    d.report(ProjectScriptRun {
        status: Status::Stopped,
        diagnostic: Some("The action was stopped. Check any files it wrote.".into()),
        ..mine
    });
    assert!(has(d.win, Role::Status, "Stopped · 1m 05s"));
    assert!(has(
        d.win,
        Role::Alert,
        "The action was stopped. Check any files it wrote."
    ));
}

#[gpui::test]
fn a_changed_action_cannot_run_until_its_new_command_is_reviewed(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter enter");
    assert!(control_bounds(&d.view, d.win, "run-action").is_some());
    let changed = SavedAction {
        command: "make everything".into(),
        revision: "later".into(),
        ..saved()
    };
    d.save(changed);
    d.settle();
    assert!(control_bounds(&d.view, d.win, "run-action").is_none());
    assert!(d.says("Review it again before running it."));
    assert!(d.says("Command · make book"));
    d.keys("enter");
    assert!(d.says("Command · make everything"));
    assert!(control_bounds(&d.view, d.win, "run-action").is_some());
    assert_eq!(d.runs(), 0);
}

#[gpui::test]
fn choosing_a_copy_reviews_and_runs_there_and_a_refusal_never_tries_another_folder(cx: &mut TestAppContext) {
    let refusal = "The project, folder or access changed. Check the destination and try again.";
    let (mut d, service) = drawer(
        cx,
        saved(),
        vec![Reply::Error {
            code: ErrorCode::Refused,
            message: refusal.into(),
            request: None,
            thread: None,
        }],
    );
    d.keys("ctrl-l shift-f10 down enter enter down enter");
    assert!(d.says(&format!("Copy · {COPY}")));
    d.keys("enter");
    d.finish();
    assert_eq!(service.join().unwrap(), [request(Some(COPY))]);
    assert!(has(d.win, Role::Status, "Did not start"));
    assert!(has(d.win, Role::Alert, refusal));
    assert_eq!(d.runs(), 1);
}

#[gpui::test]
fn long_commands_and_output_keep_run_and_stop_in_view_on_small_drawers(cx: &mut TestAppContext) {
    let long = format!("make {}", "chapter-with-a-long-name.md ".repeat(60));
    let action = SavedAction {
        command: long.trim().into(),
        ..saved()
    };
    let (mut d, _service) = drawer(cx, action, vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter enter");
    for (width, height, text) in [(240., 320., 13), (360., 300., 20), (360., 600., 20), (320., 480., 13)] {
        d.resize(width, height, text);
        d.in_view("run-action");
        assert!(d.says("Read the rest first"), "{width}x{height} at {text}");
    }
    assert_eq!(d.runs(), 0);
    for _ in 0..40 {
        if d.says("Run action") {
            break;
        }
        d.keys("enter");
        assert_eq!(d.runs(), 0);
    }
    assert!(d.says("Run action"));
    d.report(ProjectScriptRun {
        command: long,
        stdout: "Typesetting a page of the book\n".repeat(900),
        ..run(Status::Running)
    });
    d.view.update_in(d.win, |v, w, cx| {
        v.action(crate::agent::ThreadAction::ViewRun(1), w, cx);
    });
    for (width, height, text) in [(240., 320., 13), (360., 300., 20), (360., 600., 20)] {
        d.resize(width, height, text);
        d.in_view("stop-action:1");
    }
}

fn printed(lines: usize) -> String {
    (1..=lines).map(|n| format!("Page {n}\n")).collect()
}

fn printing(out: usize, err: usize) -> ProjectScriptRun {
    ProjectScriptRun {
        stdout: printed(out),
        stderr: printed(err),
        ..run(Status::Running)
    }
}

fn cut(run: ProjectScriptRun) -> ProjectScriptRun {
    ProjectScriptRun {
        stdout_truncated: true,
        stderr_truncated: true,
        stdout_omitted_bytes: 999_949_999,
        stderr_omitted_bytes: 999_949_999,
        ..run
    }
}

#[gpui::test]
fn the_newest_lines_of_both_streams_show_while_an_action_runs_and_when_it_fails(cx: &mut TestAppContext) {
    for (width, height, text) in [
        (360., 600., 13),
        (240., 480., 13),
        (360., 420., 13),
        (240., 360., 13),
        (240., 300., 13),
        (360., 300., 13),
        (240., 560., 20),
        (360., 400., 20),
        (420., 760., 20),
        (720., 900., 16),
    ] {
        let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
        d.resize(width, height, text);
        d.report(printing(1, 0));
        d.view_run(1);
        for (out, err) in [(3, 0), (80, 0), (80, 1), (90, 60), (90, 200), (900, 200)] {
            for run in [printing(out, err), cut(printing(out, err))] {
                d.report(run);
                assert_eq!(
                    d.ends_shown(),
                    [Some(true), (err > 0).then_some(true)],
                    "{width}x{height} at {text}, {out} and {err} lines"
                );
            }
        }
        d.report(ProjectScriptRun {
            status: Status::Failed,
            exit_code: Some(2),
            diagnostic: failed().diagnostic,
            ..cut(printing(950, 260))
        });
        assert_eq!(d.ends_shown(), [Some(true); 2], "{width}x{height} at {text}, failed");
        d.keys("escape");
        d.view_run(1);
        assert_eq!(
            d.ends_shown(),
            [Some(true); 2],
            "{width}x{height} at {text}, opened again"
        );
        d.win.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_short_error_shows_whole_beside_long_output_and_two_long_streams_share_the_room(cx: &mut TestAppContext) {
    for (width, height, text) in [(360., 600., 13), (240., 600., 13), (420., 800., 20)] {
        let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
        d.resize(width, height, text);
        let wrapped = "chapters/09.md:41: missing figure harbor-map.png in the ninth chapter\nError\n";
        d.report(ProjectScriptRun {
            stderr: wrapped.into(),
            ..printing(500, 0)
        });
        d.view_run(1);
        let whole = d.view.read_with(d.win, |v, _| {
            v.project_row.output.shown()[1].as_ref().unwrap().scroll.max_offset().y
        });
        assert_eq!(whole, px(0.), "{width}x{height} at {text}");
        assert_eq!(d.ends_shown(), [Some(true); 2]);
        assert!(d.output_lines()[0] >= 1.);
        d.report(printing(500, 400));
        let [out, err] = d.output_lines();
        assert!(
            (out - err).abs() < 0.2,
            "{width}x{height} at {text}: {out} and {err} lines"
        );
        let later = |out, err| ProjectScriptRun {
            elapsed_ms: 70_000,
            ..printing(out, err)
        };
        d.report(later(2, 400));
        let [out, err] = d.output_lines();
        assert!(err > out && (out - 2.).abs() < 0.1, "{out} and {err} lines");
        for long in ["chapter ".repeat(65), "\u{7b2c}".repeat(500)] {
            d.report(ProjectScriptRun {
                stdout: long,
                ..later(0, 400)
            });
            let [out, err] = d.output_lines();
            assert!(
                (out - err).abs() < 0.2,
                "{width}x{height} at {text}, one long line: {out} and {err} lines"
            );
            d.report(later(2, 401));
            let [out, err] = d.output_lines();
            assert!(err > out && (out - 2.).abs() < 0.1, "{out} and {err} lines");
        }
        d.win.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn one_press_returns_to_the_newest_output_by_pointer_or_keyboard(cx: &mut TestAppContext) {
    for pointer in [false, true] {
        let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
        d.report(printing(200, 200));
        d.view_run(1);
        let newest = "action-errors-newest";
        assert!(control_bounds(&d.view, d.win, newest).is_none());
        d.keys("pageup");
        d.report(ProjectScriptRun {
            stderr: "Missing map.png\n".into(),
            status: Status::Failed,
            ..printing(210, 0)
        });
        assert!(!d.says("Missing map.png"));
        assert!(control_bounds(&d.view, d.win, "action-output-newest").is_none());
        d.in_view(newest);
        if pointer {
            click_drawer_control(&d.view, d.win, newest);
            d.settle();
        } else {
            d.tab_to("Jump to the newest error output");
            d.keys("enter");
            assert!(has(d.win, Role::Status, "Failed · 1m 05s"));
        }
        assert!(d.says("Missing map.png"), "pointer {pointer}");
        assert_eq!(d.ends_shown(), [Some(true); 2]);
        assert!(control_bounds(&d.view, d.win, newest).is_none());
        d.keys("up down");
        d.win.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn focus_on_output_never_strands_the_keyboard_or_stops_the_action(cx: &mut TestAppContext) {
    let newest = "Jump to the newest error output";
    for (control, key) in [
        (newest, "end"),
        (newest, "pagedown pagedown"),
        ("Output · Not saved", "fits"),
    ] {
        let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
        d.report(printing(30, 200));
        d.view_run(1);
        let first = d.focused();
        d.keys("pageup");
        d.tab_to(control);
        if key == "fits" {
            d.report(printing(1, 200));
            d.report(printing(1, 201));
        } else {
            d.keys(key);
            assert_eq!(d.ends_shown(), [Some(true); 2], "{control}, {key}");
        }
        assert!(first.is_some() && d.focused() == first, "{control}, {key}");
        d.keys("home");
        assert_eq!(d.output_offset(1), px(0.), "{control}, {key}");
        d.tab_to("Error output · Not saved");
        d.keys("escape");
        assert!(!has(d.win, Role::Status, "Running · 1m 05s"), "{control}, {key}");
        d.win.update(|w, _| w.remove_window());
    }

    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.report(printing(200, 200));
    d.view_run(1);
    for output in ["Output · Not saved", "Error output · Not saved"] {
        d.tab_to(output);
        d.keys("up up enter");
        assert_eq!(d.focused().as_deref(), Some(output));
        let stopping = d
            .view
            .read_with(d.win, |v, cx| v.model.read(cx).scripts.runs.last().unwrap().stopping);
        assert!(!stopping, "{output}");
    }
}

#[gpui::test]
fn reading_back_holds_the_text_still_until_the_person_returns_to_the_end(cx: &mut TestAppContext) {
    let cut = |last: usize, omitted: u64| ProjectScriptRun {
        stderr: format!("Page 1\n[{omitted} bytes left out here]\n{}Page {last}\n", printed(400)),
        stderr_truncated: true,
        stderr_omitted_bytes: omitted,
        ..printing(50, 0)
    };
    for pointer in [false, true] {
        let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
        d.report(printing(50, 300));
        d.view_run(1);
        assert_eq!(d.ends_shown(), [Some(true); 2]);
        if pointer {
            d.wheel_over(1, -90.);
        } else {
            d.keys("pageup");
        }
        let place = d.output_offset(1);
        assert_eq!(d.ends_shown(), [Some(true), Some(false)], "pointer {pointer}");
        d.report(printing(60, 350));
        assert_eq!(d.output_offset(1), place);
        assert_eq!(d.ends_shown(), [Some(true), Some(false)], "pointer {pointer}");
        assert!(d.says("Page 350"));
        for last in [901, 902] {
            d.report(cut(last, 70_000 + last as u64));
            assert_eq!(d.output_offset(1), place);
            assert!(!d.says(&format!("Page {last}")) && d.says("Page 350"));
        }
        d.report(ProjectScriptRun {
            status: Status::Failed,
            ..cut(903, 71_000)
        });
        assert_eq!(d.output_offset(1), place, "pointer {pointer}");
        assert!(!d.says("Page 903"));
        if pointer {
            d.wheel_over(1, 9000.);
        } else {
            d.keys("end");
        }
        assert!(d.says("Page 903"));
        assert!(has(d.win, Role::Log, "Error output · 71.0 KB left out · Not saved"));
        assert_eq!(d.ends_shown(), [Some(true); 2], "pointer {pointer}");
        d.win.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn slow_scrolling_leaves_the_end_and_only_the_output_under_the_pointer_moves(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.report(printing(200, 200));
    d.view_run(1);
    let card = |d: &mut Drawer<'_>| d.view.read_with(d.win, |v, _| v.project_review_scroll().offset().y);
    let (place, errors) = (card(&mut d), d.output_offset(1));
    let before = d.output_offset(0);
    for _ in 0..10 {
        d.wheel_over(0, -2.);
    }
    assert_eq!(d.output_offset(0), before + px(20.));
    assert_eq!((card(&mut d), d.output_offset(1)), (place, errors));
    d.wheel_over(0, 500.);
    assert_eq!(d.ends_shown(), [Some(true); 2]);
}

#[gpui::test]
fn the_keyboard_reads_each_stream_back_to_its_start_and_reaches_the_command(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.report(printing(200, 200));
    d.view_run(1);
    d.keys("home");
    assert_eq!(d.output_offset(1), px(0.));
    let card = |d: &mut Drawer<'_>| d.view.read_with(d.win, |v, _| v.project_review_scroll().offset().y);
    assert!(card(&mut d) < px(0.));
    d.keys("home");
    assert_eq!(card(&mut d), px(0.));
    d.keys("end");
    assert_eq!(d.ends_shown(), [Some(true); 2]);
    d.tab_to("Output · Not saved");
    d.keys("home");
    assert_eq!(d.output_offset(0), px(0.));
    assert_eq!(d.ends_shown(), [Some(false), Some(true)]);
    d.keys("end");
    assert_eq!(d.ends_shown(), [Some(true); 2]);
}

#[gpui::test]
fn a_lever_that_kept_only_the_start_is_not_said_to_have_left_out_the_middle(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    let mut sent = serde_json::to_value(ProjectScriptRun {
        stdout_truncated: true,
        ..failed()
    })
    .unwrap();
    let fields = sent.as_object_mut().unwrap();
    for field in ["stdout_omitted_bytes", "stderr_omitted_bytes"] {
        fields.remove(field).unwrap();
    }
    d.report(serde_json::from_value(sent).unwrap());
    d.view_run(1);
    assert!(has(d.win, Role::Log, "Output · Only the start is kept · Not saved"));
    assert!(has(d.win, Role::Log, "Error output · Not saved"));
}

#[gpui::test]
fn a_run_whose_copy_disappeared_never_moves_to_the_project_folder(cx: &mut TestAppContext) {
    let (mut d, service) = drawer(
        cx,
        saved(),
        vec![Reply::Error {
            code: ErrorCode::Refused,
            message: "The project, folder or access changed. Check the destination and try again.".into(),
            request: None,
            thread: None,
        }],
    );
    d.keys("ctrl-l shift-f10 down enter enter down enter");
    d.keys("enter");
    d.finish();
    assert_eq!(service.join().unwrap(), [request(Some(COPY))]);
    let gone = SavedAction {
        copies: Vec::new(),
        ..saved()
    };
    d.save(gone.clone());
    for _ in 0..5 {
        d.keys("enter");
        assert_eq!(d.runs(), 1);
        assert!(control_bounds(&d.view, d.win, "run-action").is_none());
        assert!(d.says(&format!("Folder · {COPY}")));
        assert!(d.says("This action can’t run in this folder now."));
        d.save(gone.clone());
    }
    for (width, height, text) in [(240., 320., 13), (360., 300., 20), (360., 600., 13)] {
        d.resize(width, height, text);
        d.in_view("check-actions");
    }
    d.keys("down enter");
    assert!(d.says("Folder · /work/Books"));
    assert!(control_bounds(&d.view, d.win, "run-action").is_some());
    assert_eq!(d.runs(), 1);
}

#[gpui::test]
fn an_action_opened_from_a_thread_starts_in_that_threads_copy_even_when_it_cannot_run_there(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    deliver(&d.view, d.win, json!({"reply":"sent","thread":"t","turn":1}));
    for (source, listed, place) in [
        ("/work/Books", true, format!("Copy · {COPY}")),
        ("/work/Books", false, format!("Folder · {COPY}")),
        ("/work/Before", false, format!("Folder · {COPY}")),
        ("/docs", false, "Folder · /work/Books".into()),
    ] {
        deliver(
            &d.view,
            d.win,
            json!({"event":"threads","threads":[
                {"thread":"t","project":"one","title":"Read the ending","cwd":COPY,"turns":1,"state":"done",
                 "copy_id":"c-one","copy_path":COPY,"copy_source":source}
            ]}),
        );
        deliver(
            &d.view,
            d.win,
            json!({"reply":"resumed","thread":"t","cwd":COPY,"turns":[{"turn":1,"state":"done","message":"Read"}]}),
        );
        d.save(SavedAction {
            copies: if listed { saved().copies } else { Vec::new() },
            ..saved()
        });
        d.view.update_in(d.win, |v, w, cx| {
            v.action(crate::agent::ThreadAction::InspectProject("one".into()), w, cx);
        });
        d.settle();
        let row = if source == "/docs" { "" } else { COPY };
        click_drawer_control(&d.view, d.win, &format!("project-action:one:pdf:{row}"));
        d.settle();
        assert!(d.says(&place), "{source} {listed}");
        assert_eq!(
            control_bounds(&d.view, d.win, "run-action").is_some(),
            listed || source == "/docs",
            "{source} {listed}"
        );
        d.keys("escape escape");
    }
}

#[gpui::test]
fn a_result_stays_open_while_the_agent_runs_the_same_action_again(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.report(failed());
    d.view.update_in(d.win, |v, w, cx| {
        v.action(crate::agent::ThreadAction::ViewRun(1), w, cx);
    });
    d.settle();
    assert!(d.says("Missing map.png"));
    let again = ProjectScriptRun {
        run_id: "a-two".into(),
        ..run(Status::Running)
    };
    d.report(again);
    assert!(d.says("Missing map.png"));
    assert!(has(d.win, Role::Status, "Failed · 1m 05s · Exit code 2"));
    d.keys("enter");
    assert!(has(d.win, Role::Status, "Running · 1m 05s"));
    d.in_view("stop-action:2");
}

#[gpui::test]
fn a_finished_check_repaints_the_open_review(cx: &mut TestAppContext) {
    let project = |command: &str| {
        serde_json::from_value(json!({
            "id":"one","revision":"later","name":"Book","path":"/work/Books","folders":[],"pinned":false,
            "defaults":{},"default_workspace":"","thread_count":0,"exists_on_disk":true,"is_git_repo":false,
            "copies":[],"scripts":[{"id":"pdf","name":"Build PDF","command":command,"run_on_copy_create":false}]
        }))
        .unwrap()
    };
    let page = Reply::ProjectList(ProjectPage {
        cursor: None,
        projects: vec![project("make everything")],
    });
    let (mut d, service) = drawer(cx, saved(), vec![page]);
    d.keys("ctrl-l shift-f10 down enter enter");
    assert!(control_bounds(&d.view, d.win, "run-action").is_some());
    let model = d.view.read_with(d.win, |v, _| v.model.clone());
    d.win
        .update(|_, cx| cx.defer(move |cx| crate::launcher::refresh_scripts(&model, true, cx)));
    d.win.run_until_parked();
    service.join().unwrap();
    d.win.run_until_parked();
    assert!(control_bounds(&d.view, d.win, "run-action").is_none());
    assert!(d.says("Review it again before running it."));
}

#[gpui::test]
fn a_failed_check_is_never_shown_as_a_project_without_actions(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter");
    d.view.update(d.win, |v, cx| {
        v.model.update(cx, |m, _| assert!(m.scripts.receive(None)));
        cx.notify();
    });
    d.settle();
    assert!(!d.says("Set up actions"));
    assert!(d.says("Could not read this project’s actions"));
    while d.events.try_recv().is_ok() {}
    click_drawer_control(&d.view, d.win, "check-actions");
    assert!(matches!(d.events.recv_blocking(), Ok(Event::CheckProjectActions)));
}

#[gpui::test]
fn only_a_press_that_began_on_a_review_shown_to_its_end_runs_it(cx: &mut TestAppContext) {
    for from in ["menu", "result", "changed"] {
        for gesture in ["key", "held", "double key", "one frame", "click", "double click"] {
            for words in [1, 5, 60] {
                let case = format!("{from}, {gesture}, {words}");
                let action = SavedAction {
                    command: "make chapter-with-a-long-name.md ".repeat(words).trim().into(),
                    ..saved()
                };
                let (mut d, _service) = drawer(cx, action.clone(), vec![Reply::Ok]);
                let opener = match from {
                    "menu" => {
                        d.keys("ctrl-l shift-f10 down enter");
                        "project-action:one:pdf:"
                    }
                    "result" => {
                        d.report(failed());
                        d.view_run(1);
                        "project-action:one:pdf:"
                    }
                    _ => {
                        d.save(SavedAction {
                            command: "make book".into(),
                            ..action.clone()
                        });
                        d.keys("ctrl-l shift-f10 down enter enter");
                        d.save(SavedAction {
                            revision: "later".into(),
                            ..action
                        });
                        d.settle();
                        "project-action:one:pdf:"
                    }
                };
                let before = d.latest();
                match gesture {
                    "click" | "double click" => d.click(opener, 1),
                    "one frame" => d.win.update(|w, cx| {
                        for _ in 0..2 {
                            w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
                        }
                    }),
                    _ => d.enter(false),
                }
                d.frame();
                assert!(has(d.win, Role::Dialog, "Run Build PDF?"), "{case}");
                match gesture {
                    "held" => (0..30).for_each(|_| {
                        d.enter(true);
                        d.wait(40);
                    }),
                    "double key" => (0..6).for_each(|_| {
                        d.wait(150);
                        d.enter(false);
                    }),
                    "double click" => (2..8).for_each(|count| {
                        d.wait(150);
                        d.click("run-action", count);
                    }),
                    _ => {}
                }
                d.frame();
                assert_eq!(d.latest(), before, "{case}");
                d.settle();
                let mut pages = 0;
                while d.says("Read the rest first") {
                    d.keys("enter");
                    assert_eq!(d.latest(), before, "{case}");
                    pages += 1;
                }
                let read_on_meanwhile = gesture.starts_with("double");
                assert!(read_on_meanwhile || (pages > 0) == (words == 60), "{case}");
                if gesture.contains("click") {
                    d.click("run-action", 1);
                } else {
                    d.enter(false);
                }
                d.frame();
                assert_eq!(d.latest(), before + 1, "{case}");
                d.win.update(|w, _| w.remove_window());
            }
        }
    }
}

#[gpui::test]
fn a_review_must_be_read_again_when_the_window_or_the_text_changes_size(cx: &mut TestAppContext) {
    let action = SavedAction {
        command: "make chapter-with-a-long-name.md ".repeat(12).trim().into(),
        ..saved()
    };
    let (mut d, _service) = drawer(cx, action, vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter enter");
    d.resize(360., 700., 11);
    assert!(d.says("Run action"));
    for (width, height, text) in [(240., 320., 11), (360., 320., 20)] {
        d.resize(width, height, text);
        assert!(d.says("Read the rest first"), "{width}x{height} at {text}");
        d.keys("enter");
        assert_eq!(d.runs(), 0);
    }
    d.keys("end");
    assert!(d.says("Run action"));
    d.keys("home");
    d.keys("enter");
    assert_eq!(d.runs(), 1);
}

#[gpui::test]
fn a_pointer_press_that_began_on_another_review_runs_nothing(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter enter");
    let position = control_bounds(&d.view, d.win, "run-action").unwrap().center();
    let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    d.win.simulate_event(gpui::MouseDownEvent {
        position,
        modifiers,
        button,
        click_count: 1,
        first_mouse: false,
    });
    d.view.update_in(d.win, |v, w, cx| {
        let action = crate::agent::ThreadAction::ReviewAction {
            action: Arc::new(saved()),
            copy: Some(COPY.into()),
        };
        v.action(action, w, cx);
    });
    d.settle();
    assert!(d.says(&format!("Copy · {COPY}")));
    d.win.simulate_event(gpui::MouseUpEvent {
        position,
        modifiers,
        button,
        click_count: 1,
    });
    d.settle();
    assert_eq!(d.runs(), 0);
}

#[gpui::test]
fn a_second_press_of_run_never_stops_what_the_first_one_started(cx: &mut TestAppContext) {
    let (mut d, service) = drawer(cx, saved(), vec![Reply::ProjectScript(Box::new(failed()))]);
    d.keys("ctrl-l shift-f10 down enter enter");
    d.enter(false);
    assert_eq!(service.join().unwrap(), [request(None)]);
    d.report_now(run(Status::Running));
    d.enter(false);
    d.frame();
    assert!(has(d.win, Role::Status, "Running · 1m 05s"));
    d.settle();
    d.keys("enter");
    assert!(has(d.win, Role::Status, "Stopping · 1m 05s"));
}

#[gpui::test]
fn steady_presses_read_a_long_command_to_its_end_and_never_run_it(cx: &mut TestAppContext) {
    for pointer in [false, true] {
        for gap in [100, 200, 300, 480] {
            let action = SavedAction {
                command: "make chapter-with-a-long-name.md ".repeat(60).trim().into(),
                ..saved()
            };
            let (mut d, _service) = drawer(cx, action, vec![Reply::Ok]);
            d.keys("ctrl-l shift-f10 down enter enter");
            d.resize(420., 640., 13);
            let before = d.latest();
            for press in 0..60 {
                if pointer {
                    d.click("run-action", press + 1);
                } else {
                    d.enter(false);
                }
                d.wait(gap);
            }
            assert!(d.says("Run action"), "pointer {pointer}, every {gap} ms");
            assert_eq!(d.latest(), before, "pointer {pointer}, every {gap} ms");
            d.win.update(|w, _| w.remove_window());
        }
    }
}

#[gpui::test]
fn page_down_alone_reads_a_command_to_its_end_in_the_shortest_review(cx: &mut TestAppContext) {
    let action = SavedAction {
        command: "make chapter-with-a-long-name.md ".repeat(20).trim().into(),
        ..saved()
    };
    let (mut d, _service) = drawer(cx, action, vec![Reply::Ok]);
    d.keys("ctrl-l shift-f10 down enter enter");
    let mut read = 0;
    for height in 176_u8..200 {
        d.resize(360., f32::from(height), 13);
        d.settle();
        d.keys("home");
        d.frame();
        for _ in 0..80 {
            d.keys("pagedown");
            d.frame();
        }
        let too_short = d.says("Make the drawer or window larger");
        assert!(too_short || d.says("Run action"), "{height}");
        read += usize::from(!too_short);
    }
    assert!(read > 10, "{read}");
}

#[gpui::test]
fn pressing_stop_again_and_again_stops_the_run_half_a_second_after_it_opens(cx: &mut TestAppContext) {
    for pointer in [false, true] {
        for gap in [50, 150, 300, 450] {
            let (mut d, service) = drawer(cx, saved(), vec![Reply::ProjectScript(Box::new(failed()))]);
            d.keys("ctrl-l shift-f10 down enter enter");
            d.enter(false);
            service.join().unwrap();
            d.report_now(run(Status::Running));
            for press in 0_usize.. {
                if pointer {
                    d.click("stop-action:1", press + 1);
                } else {
                    d.enter(false);
                }
                d.frame();
                let since = press as u64 * gap;
                let stopping = has(d.win, Role::Status, "Stopping · 1m 05s");
                assert_eq!(
                    stopping,
                    since >= 500,
                    "pointer {pointer}, every {gap} ms, after {since} ms"
                );
                if stopping {
                    break;
                }
                d.wait(gap);
            }
            d.win.update(|w, _| w.remove_window());
        }
    }
}

#[gpui::test]
fn a_run_refused_for_an_old_view_reads_the_actions_again_before_another_review(cx: &mut TestAppContext) {
    let refusal =
        "The project changed after this action was reviewed. Review its command and folder, then run it again.";
    let project = serde_json::from_value(json!({
        "id":"one","revision":"later","name":"Book","path":"/work/Books","folders":[],"pinned":false,
        "defaults":{},"default_workspace":"","thread_count":0,"exists_on_disk":true,"is_git_repo":false,
        "copies":[],"scripts":[{"id":"pdf","name":"Build PDF","command":"make everything","run_on_copy_create":false}]
    }))
    .unwrap();
    let answers = vec![
        Reply::Error {
            code: ErrorCode::ProjectChanged,
            message: refusal.into(),
            request: None,
            thread: None,
        },
        Reply::ProjectList(ProjectPage {
            cursor: None,
            projects: vec![project],
        }),
    ];
    let (mut d, service) = drawer(cx, saved(), answers);
    d.keys("ctrl-l shift-f10 down enter enter");
    d.keys("enter");
    let event = loop {
        let event = d.events.recv_blocking().unwrap();
        if matches!(event, Event::ProjectActionFinished(..)) {
            break event;
        }
    };
    let model = d.view.read_with(d.win, |v, _| v.model.clone());
    d.win.update(|_, cx| {
        cx.defer(move |cx| {
            crate::handle_events(&model, vec![event], cx);
        });
    });
    d.settle();
    assert!(matches!(
        service.join().unwrap()[..],
        [_, ClientRequest::ListProjects(_)]
    ));
    d.settle();
    assert!(has(d.win, Role::Alert, refusal));
    d.keys("enter");
    assert!(d.says("Command · make everything"));
    assert!(control_bounds(&d.view, d.win, "run-action").is_some());
    assert_eq!(d.runs(), 1);
}

#[gpui::test]
fn output_of_control_codes_alone_is_not_called_empty(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    for (key, (stdout, status, says)) in (1..).zip([
        ("\u{1b}[0m\u{7}", Status::Succeeded, "No readable output."),
        ("", Status::Succeeded, "No output."),
        ("", Status::Running, "Waiting for output…"),
    ]) {
        d.report(ProjectScriptRun {
            run_id: format!("a-{key}"),
            script_id: format!("script-{key}"),
            stdout: stdout.into(),
            ..run(status)
        });
        d.view_run(key);
        assert!(d.says(says), "{says}");
    }
}

fn with_copies(count: usize, words: usize) -> SavedAction {
    let copies = ["draft-two", "draft-three"].into_iter().take(count);
    SavedAction {
        command: "make chapter-with-a-long-name.md ".repeat(words).trim().into(),
        copies: copies
            .map(|branch| ProjectCopyLocation {
                id: branch.into(),
                path: format!("/copies/{branch}/Books"),
                folder: "/work/Books".into(),
                branch: Some(branch.into()),
            })
            .collect(),
        ..saved()
    }
}

#[gpui::test]
fn an_action_runs_only_after_every_line_of_its_command_was_in_view_at_any_size(cx: &mut TestAppContext) {
    for (width, height, text, scale) in [
        (240., 240., 13, 2.),
        (360., 280., 13, 2.),
        (240., 300., 13, 2.),
        (360., 300., 20, 2.),
        (240., 360., 20, 2.),
        (420., 480., 20, 2.),
        (240., 560., 20, 2.),
        (360., 560., 20, 2.),
        (720., 600., 20, 2.),
        (360., 720., 13, 2.),
        (720., 720., 20, 2.),
        (420., 480., 13, 1.),
        (420., 480., 13, 1.25),
        (420., 760., 18, 1.25),
        (520., 760., 20, 1.25),
        (420., 640., 18, 1.5),
        (420., 640., 20, 1.5),
        (360., 300., 13, 1.75),
        (420., 640., 18, 1.75),
        (520., 760., 20, 1.75),
    ] {
        for (copies, words) in [(0, 1), (0, 60), (1, 25), (2, 1), (2, 60)] {
            for keys in [&["enter"][..], &["end", "enter"], &["pagedown", "enter"]] {
                let case =
                    format!("{width}x{height}, text {text}, scale {scale}, {copies} copies, {words} words, {keys:?}");
                let (mut d, _service) = drawer(cx, with_copies(copies, words), vec![Reply::Ok]);
                d.win.simulate_scale_factor_change(scale);
                d.resize(width, height, text);
                d.keys("ctrl-l shift-f10 down enter enter");
                let (room, mut read) = d.command_lines_in_view();
                assert!(room >= if height < 300. { 2 } else { 3 }, "{room} lines, {case}");
                for (press, key) in keys.iter().cycle().enumerate() {
                    d.in_view("run-action");
                    let whole = read.iter().all(|line| *line);
                    let goes_on = *key == "enter" && d.says("Read the rest first");
                    let before = d.win.debug_bounds("action-command");
                    d.keys(key);
                    assert!(!goes_on || d.win.debug_bounds("action-command") != before, "{case}");
                    if d.runs() > 0 {
                        assert!(whole && *key == "enter", "{case}");
                        break;
                    }
                    assert!(press < 60, "{case}");
                    for (line, now) in read.iter_mut().zip(d.command_lines_in_view().1) {
                        *line |= now;
                    }
                }
                d.win.update(|w, _| w.remove_window());
            }
        }
    }
}

#[gpui::test]
fn a_drawer_too_short_for_a_line_asks_for_room_and_never_runs(cx: &mut TestAppContext) {
    for (copies, words) in [(0, 1), (2, 1), (2, 60)] {
        let (mut d, _service) = drawer(cx, with_copies(copies, words), vec![Reply::Ok]);
        d.keys("ctrl-l shift-f10 down enter enter");
        for height in [100., 120., 140., 160.] {
            d.resize(360., height, 20);
            for keys in ["enter", "end enter", "home enter", "pagedown enter"].repeat(8) {
                d.keys(keys);
                assert_eq!(d.runs(), 0, "{height}, {copies} copies, {words} words");
            }
            assert!(
                d.says("Read the rest first, Make the drawer or window larger"),
                "{height}"
            );
        }
        d.resize(420., 480., 20);
        for _ in 0..30 {
            if d.runs() == 0 {
                d.keys("enter");
            }
        }
        assert_eq!(d.runs(), 1);
        d.win.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_stop_that_failed_says_so_beside_the_run_when_no_panel_is_open(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.keys("ctrl-l");
    for (id, name) in [("a-other", "Run tests"), ("a-one", "Build PDF")] {
        d.report(ProjectScriptRun {
            run_id: id.into(),
            script_id: id.into(),
            name: name.into(),
            ..run(Status::Running)
        });
    }
    assert!(has(d.win, Role::Status, "Build PDF · Running · 1 more"));
    d.view.update(d.win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.scripts.stop_failed(2, "Could not confirm Stop. Try again.".into());
        });
        cx.notify();
    });
    d.settle();
    assert!(has(d.win, Role::Status, "Build PDF · Could not stop · 1 more"));
    d.view_run(2);
    assert!(has(d.win, Role::Alert, "Could not confirm Stop. Try again."));
    d.keys("escape");
    let failure = ProjectScriptRun {
        script_id: "a-one".into(),
        ..failed()
    };
    d.report(failure);
    assert!(!d.says("Could not stop"));
}

#[gpui::test]
fn a_pointer_held_down_since_a_run_opened_never_stops_it(cx: &mut TestAppContext) {
    let (mut d, _service) = drawer(cx, saved(), vec![Reply::Ok]);
    d.report(run(Status::Running));
    d.view.update_in(d.win, |v, w, cx| {
        v.action(crate::agent::ThreadAction::ViewRun(1), w, cx);
    });
    d.frame();
    let position = control_bounds(&d.view, d.win, "stop-action:1").unwrap().center();
    let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    for held in [600, 0] {
        d.win.simulate_mouse_down(position, button, modifiers);
        d.wait(held);
        d.win.simulate_mouse_up(position, button, modifiers);
        d.frame();
        let stopping = has(d.win, Role::Status, "Stopping · 1m 05s");
        assert_eq!(stopping, held == 0);
    }
}
