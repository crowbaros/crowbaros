mod versions;

use super::projects::{control_bounds, deliver, has};
use super::{click_drawer_control, drawer_test_model, focus_button, text_size};
use crate::{
    agent::{
        AgentController, AgentEvent, AgentIntent, CommandSender, ThreadAction,
        controller::{DraftArchive, DraftPlace, FolderAction, ProjectPanel},
        types::{AgentCommand, SavedAction, StatusInfo},
    },
    drawer::AgentSurface,
};
use crowbar_protocol::lever::{CheckWorkFolder, CopyStart, CreateProjectCopy, ProjectCopyLocation};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::sync::{Arc, mpsc::Receiver};

const KEY: &str = "00000000000000000000000000000001";

fn desk(cx: &mut TestAppContext, large: bool) -> (Entity<crate::model::Model>, Receiver<AgentCommand>) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = drawer_test_model(cx);
    let (sender, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent_tx = Some(sender);
        m.agent = AgentController::restore(DraftArchive::default(), 1);
        m.agent.handle_event(AgentEvent::Connected {
            status: StatusInfo {
                lever_version: "test".into(),
                harness_started: true,
                harnesses: vec!["OpenCode".into()],
                harness_ids: vec!["opencode".into()],
                sign_in: Default::default(),
                free_hosted_models: true,
                models_chosen: true,
                default_mode: Some("full-access".into()),
                new_thread: Default::default(),
                last_pick: Default::default(),
                settings_error: None,
            },
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        for message in [
            json!({"event":"projects","projects":[{"id":"one","name":"Books","primary":"/work/Books"}]}),
            json!({"reply":"models","instance":"opencode","supported":true,
                "models":[{"id":"zen/big-pickle","name":"Big Pickle"}],"default":"zen/big-pickle"}),
        ] {
            m.agent
                .handle_event(crate::agent::wire::parse_agent_event(&message).unwrap());
        }
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("one".into())));
        if large {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = text_size(20);
            m.themes = Some(catalog);
        }
    });
    (model, commands)
}

fn hear(view: &Entity<AgentSurface>, win: &mut VisualTestContext, event: AgentEvent) {
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
}

fn folder(view: &Entity<AgentSurface>, win: &mut VisualTestContext, more: &Value) {
    let mut found = json!({"project":"one","folder":"/work/Books"});
    found.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let event = AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: "one".into(),
            folder: Some("/work/Books".into()),
            request_id: None,
        },
        found: Ok(serde_json::from_value(found).unwrap()),
    };
    hear(view, win, event);
}

fn made(view: &Entity<AgentSurface>, win: &mut VisualTestContext, ready: bool) {
    let copy = json!({
        "id":"c-one","project":"one","key":KEY,"start":"current","created_at":1,"files":3,"bytes":26,
        "exclusions":[{"reason":"sensitive","count":1,"examples":[".env"]}],
        "source":{"path":"/work/Books","identity":"source"},
        "working":{"path":"/state/copies/c-one","identity":"copy"}
    });
    let made = if ready {
        Ok(serde_json::from_value(copy).unwrap())
    } else {
        Err("There is not enough free space.".into())
    };
    hear(view, win, AgentEvent::CopyFinished { key: KEY.into(), made });
}

fn copies(commands: &Receiver<AgentCommand>) -> Vec<CreateProjectCopy> {
    commands
        .try_iter()
        .filter_map(|command| match command {
            AgentCommand::CreateProjectCopy(request) => Some(request),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_draft_offers_a_copy_beside_another_writer_and_every_step_works_from_the_keyboard(cx: &mut TestAppContext) {
    let (model, commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Rewrite the ending");
    assert!(has(win, Role::Status, "Project folder /work/Books"));
    assert!(!has(win, Role::Button, "Use a separate copy"));
    folder(
        &view,
        win,
        &json!({"writers":[{"thread":"other","title":"Check the notes","files":["two.md"],"count":1}]}),
    );
    assert!(has(
        win,
        Role::Status,
        "“Check the notes” is working here on two.md. Lever can’t tell what else it will change."
    ));
    assert!(has(win, Role::Button, "Check & send"));
    focus_button(win, "Use a separate copy");
    win.simulate_keystrokes("enter");
    let started = copies(&commands);
    assert_eq!(started.len(), 1);
    assert_eq!((started[0].key.as_str(), &started[0].start), (KEY, &CopyStart::Current));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert!(has(win, Role::Status, "Copying /work/Books…"));
    focus_button(win, "Cancel copy");
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Alert, "You cancelled the copy. Nothing was sent."));
    win.simulate_input(" at");
    made(&view, win, false);
    focus_button(win, "Try again");
    win.simulate_keystrokes("enter");
    assert_eq!(copies(&commands), started);
    win.simulate_input(" dusk");
    made(&view, win, false);
    assert!(has(win, Role::Alert, "There is not enough free space."));
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Rewrite the ending at dusk");
        assert!(m.agent.render_snapshot().send_blocker().is_some());
    });
    win.simulate_keystrokes("enter");
    model.read_with(win, |m, _| assert!(!m.agent.state().sending()));
    focus_button(win, "Try again");
    win.simulate_keystrokes("enter");
    assert_eq!(copies(&commands), started);
    made(&view, win, true);
    assert!(has(win, Role::Status, "Works in a separate copy of /work/Books"));
    assert!(has(
        win,
        Role::Status,
        "Left out 1 item with a sensitive name (.env). The copy is in /state/copies/c-one."
    ));
    win.simulate_resize(size(px(428.), px(480.)));
    win.run_until_parked();
    assert!(has(
        win,
        Role::Status,
        "Works in a separate copy of /work/Books, in /state/copies/c-one"
    ));
    assert!(has(win, Role::Status, "Left out 1 item with a sensitive name (.env)."));
}

#[gpui::test]
fn an_action_opened_from_a_draft_starts_in_the_copy_the_draft_chose(cx: &mut TestAppContext) {
    let (model, _commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.action(
                ThreadAction::WorkFolder(FolderAction::Create(CopyStart::Current)),
                w,
                cx,
            );
        });
    });
    made(&view, win, true);
    folder(&view, win, &json!({"setup":["Install"]}));
    assert!(has(
        win,
        Role::Status,
        "Left out 1 item with a sensitive name (.env). The copy is in /state/copies/c-one. Setup has not run here. \
         To set it up, run Install from the project’s menu."
    ));
    let mut action = SavedAction::sample("one", "install", "/work/Books");
    action.copies.push(ProjectCopyLocation {
        id: "c-one".into(),
        path: "/state/copies/c-one".into(),
        folder: "/work/Books".into(),
        branch: None,
    });
    model.update(win, |m, _| {
        assert!(m.scripts.receive(Some(vec![Arc::new(action)])));
    });
    win.update(|w, cx| {
        view.update(cx, |v, cx| v.action(ThreadAction::InspectProject("one".into()), w, cx));
    });
    win.run_until_parked();
    click_drawer_control(&view, win, "project-action:one:install:/state/copies/c-one");
    model.read_with(win, |m, _| {
        let ProjectPanel::Action { copy, .. } = &m.agent.project().panel else {
            panic!("the review is not open");
        };
        assert_eq!(copy.as_deref(), Some("/state/copies/c-one"));
    });
}

#[gpui::test]
fn an_earlier_copy_keeps_the_chosen_turn_and_draft_when_cancelled_and_retried(cx: &mut TestAppContext) {
    let (model, commands) = desk(cx, true);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Read an earlier ending");
    focus_button(win, "Choose where to work");
    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
    let points: Vec<_> = (1..=5)
        .rev()
        .map(|turn| json!({"point":{"thread":"t-book","turn":turn},"title":"Rework the ending"}))
        .collect();
    folder(&view, win, &json!({"recovery_points":points}));
    assert!(has(win, Role::Button, "Before turn 5 · Rework the ending, t-book"));
    assert!(!has(win, Role::Button, "Before turn 2 · Rework the ending, t-book"));
    assert!(has(win, Role::Button, "Show all 5 recovery points"));
    focus_button(win, "Before turn 3 · Rework the ending, t-book");
    for (key, id) in [("tab", "copy-points"), ("enter", "copy-new:before:t-book:2")] {
        win.simulate_keystrokes(key);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let area = view.read_with(win, |v, _| v.project_review_scroll().bounds());
        let row = control_bounds(&view, win, id).unwrap();
        assert!(
            row.top() >= area.top() - px(1.) && row.bottom() <= area.bottom() + px(1.),
            "{id} {row:?} {area:?}"
        );
    }
    win.simulate_keystrokes("enter");
    let started = copies(&commands);
    assert_eq!(started.len(), 1);
    assert_eq!(
        serde_json::to_value(&started[0].start).unwrap(),
        json!({"recovery-point":points[3]["point"]})
    );
    assert_eq!(started[0].folder.as_deref(), Some("/work/Books"));
    focus_button(win, "Cancel copy");
    win.simulate_keystrokes("enter");
    made(&view, win, false);
    focus_button(win, "Try again");
    win.simulate_keystrokes("enter");
    assert_eq!(copies(&commands), started);
    let copy = json!({
        "id":"c-one","project":"one","key":KEY,"start":started[0].start,"created_at":1,"files":3,"bytes":26,
        "exclusions":[{"reason":"sensitive","count":1,"examples":[]}],
        "source":{"path":"/work/Books","identity":"source"},
        "working":{"path":"/state/copies/c-one","identity":"copy"}
    });
    let made = Ok(serde_json::from_value(copy).unwrap());
    hear(&view, win, AgentEvent::CopyFinished { key: KEY.into(), made });
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert!(has(
        win,
        Role::Status,
        "Before turn 2 in t-book. Left out 1 item with a sensitive name."
    ));
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Read an earlier ending");
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn showing_every_branch_moves_the_keyboard_to_the_first_new_one(cx: &mut TestAppContext) {
    let (model, commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    focus_button(win, "Choose where to work");
    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
    folder(
        &view,
        win,
        &json!({"git":{"committed":true,"branches":["a","b","c","d","e","f","g"]}}),
    );
    focus_button(win, "Show all 7 branches");
    win.simulate_keystrokes("enter");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(!has(win, Role::Button, "Show all 7 branches"));
    win.simulate_keystrokes("enter");
    assert_eq!(copies(&commands)[0].start, CopyStart::Branch("f".into()));
}

#[gpui::test]
fn the_picker_offers_git_starts_only_for_git_and_keeps_the_focused_row_in_view(cx: &mut TestAppContext) {
    for (width, large) in [(360., false), (428., true)] {
        let (model, commands) = desk(cx, large);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(600.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        focus_button(win, "Choose where to work");
        win.simulate_keystrokes("enter");
        assert!(has(win, Role::Dialog, "Where to work"));
        deliver(
            &view,
            win,
            json!({"reply":"project-copies","copies":[
                {"copy":{"id":"c-used","project":"one","key":"b","start":"current","created_at":1,"files":3,"bytes":26,
                    "exclusions":[],"source":{"path":"/work/Books","identity":"source"},
                    "working":{"path":"/state/copies/c-used","identity":"b"}},
                 "source_available":true,"working_available":true,"used_by":{"thread":"other","title":"Draw the map"}}
            ]}),
        );
        folder(&view, win, &json!({}));
        for git in ["copy-new:commit", "copy-new:remote", "copy-new:branch:edition"] {
            assert!(control_bounds(&view, win, git).is_none(), "{git}");
        }
        assert!(has(
            win,
            Role::Label,
            "Edits in a copy leave the project’s folder as it is. A copy leaves out files with sensitive names and \
             generated files. You see which before you send."
        ));
        assert!(has(
            win,
            Role::Button,
            "Current work, /state/copies/c-used, Everything was copied., “Draw the map” works here."
        ));
        folder(
            &view,
            win,
            &json!({"git":{"branch":"main","committed":true,"branches":["edition","main"],"remote_default":"origin/main"}}),
        );
        assert!(control_bounds(&view, win, "copy-new:branch:main").is_none());
        assert!(has(
            win,
            Role::Label,
            "Edits in a copy leave the project’s folder as it is. A copy has the committed files. It leaves out edits \
             to those with sensitive names, and other files that have such names or are generated. You see which \
             before you send."
        ));
        let area = view.read_with(win, |v, _| v.project_review_scroll().bounds());
        assert!(area.right() <= px(width), "{area:?}");
        for name in [
            "Branch edition",
            "origin/main, Default branch, as last fetched",
            "Last commit, main, without edits that are not committed",
        ] {
            focus_button(win, name);
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let area = view.read_with(win, |v, _| v.project_review_scroll().bounds());
            let id = match name.split([',', ' ']).next().unwrap() {
                "Branch" => "copy-new:branch:edition",
                "Last" => "copy-new:commit",
                _ => "copy-new:remote",
            };
            let row = control_bounds(&view, win, id).unwrap();
            assert!(
                row.top() >= area.top() - px(1.) && row.bottom() <= area.bottom() + px(1.),
                "{name} {row:?} {area:?}"
            );
        }
        win.simulate_keystrokes("enter");
        let started = copies(&commands);
        assert_eq!(started[0].start, CopyStart::Revision("HEAD".into()));
        assert!(!has(win, Role::Dialog, "Where to work"));
    }
}

#[gpui::test]
fn the_line_above_the_message_box_fits_a_narrow_drawer_in_large_text(cx: &mut TestAppContext) {
    for (width, height, large) in [(360., 560., false), (360., 800., true), (900., 800., true)] {
        let (model, _commands) = desk(cx, large);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(height)));
        folder(
            &view,
            win,
            &json!({"writers":[{"thread":"other","title":"Check every footnote and reference in the last three chapters",
                "files":["chapters/two.md"],"count":4}]}),
        );
        click_drawer_control(&view, win, "work-folder");
        assert!(has(win, Role::Dialog, "Where to work"));
        deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
        win.simulate_keystrokes("escape");
        assert!(!has(win, Role::Dialog, "Where to work"));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        for control in ["work-folder", "send"] {
            let bounds = control_bounds(&view, win, control).unwrap();
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.bottom() <= px(height),
                "{width} × {height} {control} {bounds:?}"
            );
        }
        let place = model.read_with(win, |m, _| {
            m.agent.render_snapshot().work_place.unwrap().workspace.place
        });
        assert_eq!(place, DraftPlace::Folder);
    }
}

#[gpui::test]
fn a_folder_lever_could_not_check_is_checked_again_from_the_keyboard(cx: &mut TestAppContext) {
    const LINE: &str = "Lever can’t tell who else works here. The folder is missing.";
    let (model, commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    let looks = || {
        let looked = |command: &AgentCommand| matches!(command, AgentCommand::CheckWorkFolder(_));
        commands.try_iter().filter(looked).count()
    };
    let missing = || AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: "one".into(),
            folder: Some("/work/Books".into()),
            request_id: None,
        },
        found: Err("The folder is missing.".into()),
    };
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Rewrite the ending");
    hear(&view, win, missing());
    assert!(has(win, Role::Status, "Project folder /work/Books"));
    assert!(has(win, Role::Status, LINE));
    assert!(has(win, Role::Button, "Check & send"));
    looks();
    focus_button(win, "Check again");
    win.simulate_keystrokes("enter");
    assert_eq!(looks(), 1);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert!(has(win, Role::Status, "Checking who else works here…"));
    assert!(!has(win, Role::Button, "Check again"));
    hear(&view, win, missing());

    focus_button(win, "Choose where to work");
    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
    hear(&view, win, missing());
    assert!(has(win, Role::Dialog, "Where to work"));
    assert!(has(win, Role::Status, LINE));
    looks();
    focus_button(win, "Check again");
    win.simulate_keystrokes("enter");
    assert_eq!(looks(), 1);
    assert!(has(win, Role::Status, "Checking who else works here…"));
    folder(&view, win, &json!({}));
    assert!(has(win, Role::Dialog, "Where to work"));
    assert!(!has(win, Role::Button, "Check again"));
    win.simulate_keystrokes("escape");
    assert!(!has(win, Role::Dialog, "Where to work"));
    assert!(has(win, Role::Status, "Works in /work/Books"));

    folder(&view, win, &json!({"copy_by_default":true}));
    hear(&view, win, AgentEvent::FilesEdited(None));
    hear(&view, win, missing());
    assert!(has(
        win,
        Role::Status,
        "This project starts in a separate copy of /work/Books"
    ));
    assert!(has(win, Role::Button, "Make a copy"));
    hear(&view, win, AgentEvent::FilesEdited(None));
    folder(&view, win, &json!({}));

    hear(&view, win, AgentEvent::Disconnected);
    assert!(has(
        win,
        Role::Status,
        "Lever can’t tell who else works here. Lever is offline."
    ));
    assert!(!has(win, Role::Button, "Check again"));
}

#[gpui::test]
fn a_focused_control_that_goes_by_itself_leaves_the_keyboard_working(cx: &mut TestAppContext) {
    let (model, commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    let missing = || AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: "one".into(),
            folder: Some("/work/Books".into()),
            request_id: None,
        },
        found: Err("The folder is missing.".into()),
    };
    let works = |win: &mut VisualTestContext, gone: &str, next: &str| {
        assert!(!has(win, Role::Button, gone), "{gone}");
        deliver(
            &view,
            win,
            json!({"reply":"models","instance":"opencode","supported":true,
                "models":[{"id":"zen/big-pickle","name":"Big Pickle"}],"default":"zen/big-pickle"}),
        );
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.render_snapshot().send_blocker(), None, "{gone}");
        });
        win.simulate_keystrokes("enter");
        model.read_with(win, |m, _| assert!(!m.agent.state().sending(), "{gone}"));
        win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w), "{gone}"));
        focus_button(win, next);
    };
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Rewrite the ending");

    hear(&view, win, missing());
    focus_button(win, "Check again");
    hear(&view, win, AgentEvent::FilesEdited(None));
    folder(&view, win, &json!({}));
    works(win, "Check again", "Choose where to work");

    folder(
        &view,
        win,
        &json!({"writers":[{"thread":"other","title":"Check the notes","files":["two.md"],"count":1}]}),
    );
    focus_button(win, "Use a separate copy");
    folder(&view, win, &json!({}));
    works(win, "Use a separate copy", "Choose where to work");

    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
    folder(&view, win, &json!({"git":{"committed":true,"branches":["edition"]}}));
    focus_button(win, "Branch edition");
    folder(&view, win, &json!({"git":{"committed":true,"branches":[]}}));
    works(win, "Branch edition", "Current work, With edits that are not committed");

    win.simulate_keystrokes("enter");
    assert_eq!(copies(&commands).len(), 1);
    focus_button(win, "Cancel copy");
    made(&view, win, true);
    works(win, "Cancel copy", "Choose where to work");
    assert!(copies(&commands).is_empty());
}

#[gpui::test]
fn the_keyboard_works_after_the_line_it_was_on_goes(cx: &mut TestAppContext) {
    let (model, _commands) = desk(cx, false);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    let line = |win: &VisualTestContext| model.read_with(win, |m, _| m.agent.render_snapshot().work_place.is_some());
    win.update(|w, cx| w.focus(&view.read(cx).work_place_focus().clone(), cx));
    win.run_until_parked();
    assert!(line(win));
    model.update(win, |m, cx| {
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::List));
        cx.notify();
    });
    win.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    win.run_until_parked();
    assert!(!line(win));
    win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
}

#[gpui::test]
fn the_keyboard_works_after_the_line_goes_with_the_button_it_was_on(cx: &mut TestAppContext) {
    for button in ["Check again", "Choose where to work"] {
        let (model, _commands) = desk(cx, false);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        hear(
            &view,
            win,
            AgentEvent::WorkFolder {
                request: CheckWorkFolder {
                    project: "one".into(),
                    folder: Some("/work/Books".into()),
                    request_id: None,
                },
                found: Err("The folder is missing.".into()),
            },
        );
        focus_button(win, button);
        deliver(&view, win, json!({"event":"projects","projects":[]}));
        assert!(!has(win, Role::Group, "Where to work"), "{button}");
        win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w), "{button}"));
        win.simulate_keystrokes("tab");
        win.update(|w, cx| {
            let focused = w.focused(cx);
            assert!(
                focused.is_some_and(|focused| focused != view.read(cx).focus),
                "{button}"
            );
        });
        win.simulate_keystrokes("ctrl-shift-p");
        assert!(
            model.read_with(win, |m, _| m.agent.project().picking_destination()),
            "{button}"
        );
    }
}

#[gpui::test]
fn removing_copies_from_the_keyboard_reviews_names_and_waits_for_a_second_decision(cx: &mut TestAppContext) {
    use crate::agent::types::CopyResponse;
    use crowbar_protocol::lever::ReviewCopies;

    let (model, commands) = desk(cx, true);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 400., false, cx));
    win.simulate_resize(size(px(400.), px(620.)));
    win.update(|window, cx| window.focus(&view.read(cx).input.focus_handle(cx), cx));
    focus_button(win, "Choose where to work");
    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
    folder(&view, win, &json!({}));
    focus_button(win, "Manage copies");
    win.simulate_keystrokes("enter");
    let query = || {
        let checks = commands
            .try_iter()
            .filter_map(|command| match command {
                AgentCommand::ManageCopies {
                    key,
                    target,
                    confirmation,
                } => Some((key, target, confirmation)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(checks.len(), 1, "{checks:?}");
        checks.into_iter().next().unwrap()
    };
    let row = json!({
        "copy":{"id":"c-one","project":"one","key":"a","start":"current","created_at":1,"files":3,"bytes":26,
            "exclusions":[],"source":{"path":"/work/Books","identity":"source"},
            "working":{"path":"/state/copies/c-one","identity":"copy"}},
        "used_by":{"thread":"t-one","title":"Check the map"},"group":"g-test","bytes":4096,
        "work":{"unique":{"edits":1,"paths":["map.svg"],"commits":0,"revisions":[]}}
    });
    let reply = |key: String, target: &ReviewCopies, confirmation: Option<&str>, discard: bool| {
        let review = serde_json::from_value(json!({
            "target":target,"copies":[row],"confirmation":confirmation,"discard":discard,
        }))
        .unwrap();
        AgentEvent::CopiesChecked {
            key,
            result: Ok(CopyResponse::Review(review)),
        }
    };
    let (key, target, token) = query();
    assert_eq!(
        target,
        ReviewCopies::Project {
            project: "one".into(),
            before: None
        }
    );
    assert!(token.is_none());
    hear(&view, win, reply(key, &target, None, false));
    assert!(has(win, Role::Dialog, "Project copies"));
    assert!(has(
        win,
        Role::Group,
        "Check the map (t-one) · 4.0 KiB\nc-one\nGroup g-test\n1 unique file · map.svg"
    ));
    assert!(has(win, Role::Button, "Review removal · c-one"));
    focus_button(win, "Review group g-test");
    win.simulate_keystrokes("enter");
    let (key, target, token) = query();
    assert_eq!(target, ReviewCopies::Group { group: "g-test".into() });
    assert!(token.is_none());
    hear(&view, win, reply(key, &target, Some("first"), false));
    assert!(has(win, Role::Dialog, "Remove this copy?"));
    assert!(!has(win, Role::Button, "Discard and remove"));
    focus_button(win, "Review unique work");
    win.simulate_keystrokes("enter");
    let (key, checked, token) = query();
    assert_eq!(target, checked);
    assert_eq!(token.as_deref(), Some("first"));
    hear(&view, win, reply(key, &target, Some("second"), true));
    assert!(has(win, Role::Dialog, "Discard the unique work too?"));
    assert!(has(win, Role::Button, "Keep"));
    assert!(!has(win, Role::Button, "Review unique work"));
    focus_button(win, "Discard and remove");
    win.simulate_keystrokes("enter");
    let (key, checked, token) = query();
    assert_eq!(target, checked);
    assert_eq!(token.as_deref(), Some("second"));
    hear(
        &view,
        win,
        AgentEvent::CopiesChecked {
            key,
            result: Ok(CopyResponse::Removed(vec!["c-one".into()])),
        },
    );
    assert!(has(win, Role::Status, "Copy removed. Thread history stays available."));
    win.simulate_keystrokes("escape");
    assert!(!has(win, Role::Dialog, "Project copies"));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn a_wide_project_thread_reopens_saved_results_when_no_copy_remains(cx: &mut TestAppContext) {
    use crate::agent::types::CopyResponse;
    use crowbar_protocol::lever::{IntegrationAction, ReviewCopies};
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = super::child_drawer(cx);
    let (sender, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(sender));
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1280., false, cx));
    win.simulate_resize(size(px(1280.), px(860.)));
    win.update(|window, cx| window.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"one","name":"Books","primary":"/work/Books"}]}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Read","project":"one","cwd":"/work/Books","mode":"full-access"}
        ]}),
    );
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","mode":"full-access","turns":[
            {"turn":1,"message":"Read","state":"done","answer":"Done."}
        ]}),
    );
    for (width, more) in [(888., true), (919., true), (920., false), (1280., false)] {
        win.simulate_resize(size(px(width), px(860.)));
        win.run_until_parked();
        assert_eq!(has(win, Role::Button, "More for this thread"), more, "{width}");
        assert_eq!(has(win, Role::Button, "Project copies"), !more, "{width}");
    }
    focus_button(win, "Project copies");
    win.simulate_keystrokes("enter");
    let (key, target) = commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ManageCopies {
                key,
                target,
                confirmation: None,
            } => Some((key, target)),
            _ => None,
        })
        .unwrap();
    assert!(matches!(&target, ReviewCopies::Project { project, .. } if project == "one"));
    let review = serde_json::from_value(json!({"target":target,"copies":[],"discard":false})).unwrap();
    hear(
        &view,
        win,
        AgentEvent::CopiesChecked {
            key,
            result: Ok(CopyResponse::Review(review)),
        },
    );
    focus_button(win, "Saved results");
    win.simulate_keystrokes("enter");
    assert!(commands.try_iter().any(|command| matches!(command,
        AgentCommand::Integrate { request, .. } if request.project == "one"
            && matches!(request.action, IntegrationAction::History { before: None }))));
}

#[gpui::test]
fn keyboard_copy_choices_do_not_apply_until_confirmed_and_recovery_uses_its_own_preview(cx: &mut TestAppContext) {
    use crate::agent::types::CopyResponse;
    use crowbar_protocol::lever::IntegrationAction as Action;
    let (model, commands) = desk(cx, true);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 400., false, cx));
    win.simulate_resize(size(px(400.), px(610.)));
    win.update(|window, cx| window.focus(&view.read(cx).input.focus_handle(cx), cx));
    let choose = |win: &mut VisualTestContext, label: &str| {
        focus_button(win, label);
        win.simulate_keystrokes("enter");
    };
    let next = || {
        let (key, request) = commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::Integrate { key, request } => Some((key, request)),
                _ => None,
            })
            .expect("one review step");
        assert_eq!(request.project, "one");
        (key, request.action)
    };
    let reply = |key: String, response: Value| AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Integration {
            view: Box::new(serde_json::from_value(response).unwrap()),
            check: None,
        }),
    };
    let destination = json!({"path":"/work/Books","identity":"source"});
    let source = json!({"copy":"c-one","thread":"t-one","folder":{"path":"/copies/c-one","identity":"copy"},
        "task":null,"start":"earlier","revision":"latest"});
    let change =
        json!({"id":"one","path":"chapter.txt","kind":"modified","line":1,"copy":"c-one","detail":"-noon\n+nine\n"});
    let comparison = json!({"type":"compared","sources":[source],"changes":[change],
        "destination":destination,"other_acts":1,"incomplete":false});
    let file = json!({"path":"chapter.txt","changes":["one"],"detail":"-noon\n+nine\n","unchanged":false});
    let preview = json!({"type":"preview","files":[file],"sources":[source],"other_acts":1,
        "destination":destination,"digest":"apply"});
    let row = json!({
        "copy":{"id":"c-one","project":"one","key":"a","start":"current","created_at":1,"files":1,"bytes":26,
            "exclusions":[],"source":destination,"working":source["folder"]},
        "used_by":{"thread":"t-one","title":"Check sailing times"},"bytes":4096,
        "work":{"unique":{"edits":1,"paths":["chapter.txt"],"commits":0,"revisions":[]}}
    });
    let open = |win: &mut VisualTestContext| {
        choose(win, "Choose where to work");
        deliver(&view, win, json!({"reply":"project-copies","copies":[]}));
        folder(&view, win, &json!({}));
        choose(win, "Manage copies");
        let (key, target) = commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ManageCopies { key, target, .. } => Some((key, target)),
                _ => None,
            })
            .unwrap();
        let review = serde_json::from_value(json!({"target":target,"copies":[row],"discard":false})).unwrap();
        hear(
            &view,
            win,
            AgentEvent::CopiesChecked {
                key,
                result: Ok(CopyResponse::Review(review)),
            },
        );
        choose(win, "Select copy c-one");
        choose(win, "Compare (1)");
        let (key, action) = next();
        assert_eq!(
            action,
            Action::Compare {
                copies: vec!["c-one".into()]
            }
        );
        hear(&view, win, reply(key, comparison.clone()));
        assert!(has(win, Role::Dialog, "Choose changes"));
        choose(win, "Keep change · Edit chapter.txt · line 1 · c-one");
        choose(win, "Preview (1)");
        let (key, action) = next();
        assert_eq!(
            action,
            Action::Preview {
                copies: vec!["c-one".into()],
                selected: vec!["one".into()]
            }
        );
        hear(&view, win, reply(key, preview.clone()));
        assert!(has(win, Role::Dialog, "Review selected changes"));
    };
    open(win);
    win.simulate_keystrokes("escape");
    assert!(
        !commands
            .try_iter()
            .any(|command| matches!(command, AgentCommand::Integrate { .. }))
    );
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    open(win);
    choose(win, "Apply selection");
    let (cancelled, submitting) = next();
    assert!(matches!(submitting, Action::Apply { .. }));
    assert!(has(win, Role::Button, "Stop"));
    win.simulate_keystrokes("escape");
    assert!(
        commands
            .try_iter()
            .any(|command| matches!(command, AgentCommand::CancelIntegration(key) if key == cancelled))
    );
    assert!(has(
        win,
        Role::Alert,
        "Stop requested. Review saved results to see which files changed."
    ));
    hear(&view, win, reply(cancelled, preview.clone()));
    assert!(!has(win, Role::Button, "Apply selection"));
    assert!(has(win, Role::Button, "Saved results"));
    win.simulate_keystrokes("escape");
    open(win);
    choose(win, "Apply selection");
    let (key, action) = next();
    assert_eq!(
        action,
        Action::Apply {
            copies: vec!["c-one".into()],
            selected: vec!["one".into()],
            preview: "apply".into()
        }
    );
    let mut saved = json!({"type":"receipt","point":"i-first","project":"one","destination":destination,
        "destination_revision":"new","at":1,"sources":[source],"selected":[change],
        "state":"applied","written":["chapter.txt"],"left":[],"other_acts":1});
    hear(&view, win, reply(key, saved.clone()));
    assert!(has(win, Role::Status, "Applied · no project check"));
    choose(win, "Review result");
    let (key, action) = next();
    assert_eq!(
        action,
        Action::Review {
            point: "i-first".into()
        }
    );
    let reviewed = json!({"type":"review","receipt":saved,"current":true,"revision":"project","checks":[],
        "recovery":{"destination":destination,"digest":"undo","files":[file]}});
    hear(&view, win, reply(key, reviewed));
    choose(win, "Recover files");
    let (key, action) = next();
    assert_eq!(
        action,
        Action::Recover {
            point: "i-first".into(),
            preview: "undo".into()
        }
    );
    saved["state"] = json!("recovered");
    hear(&view, win, reply(key, saved));
    assert!(has(win, Role::Status, "Recovered"));
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}
