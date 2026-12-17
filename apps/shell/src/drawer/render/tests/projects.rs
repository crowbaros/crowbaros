// SPDX-License-Identifier: MIT
mod clone;
mod moves;
mod organization;

use super::{click_drawer_control, drawer_test_model, new_thread_before_inventory};
use crate::{
    agent::{AgentEvent, AgentIntent, controller::ProjectPanel, types::StatusInfo, wire::parse_agent_event},
    drawer::{AgentSurface, ProjectStep},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn bind(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
}

fn deliver(view: &Entity<AgentSurface>, win: &mut VisualTestContext, message: Value) {
    let event = parse_agent_event(&message).unwrap();
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
}

fn has(win: &mut VisualTestContext, role: Role, name: &str) -> bool {
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .any(|(_, node)| node.role() == role && node.label() == Some(name))
}

fn projects() -> Value {
    json!({"event":"projects","projects":[
        {"id":"one","name":"Books","primary":"/work/Books","folders":["/docs"]},
        {"id":"two","name":"Books","primary":"/other/Books"}
    ]})
}

fn connected_before_first_model() -> AgentEvent {
    AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "test".into(),
            harness_started: false,
            harnesses: Vec::new(),
            harness_ids: Vec::new(),
            free_hosted_models: false,
            models_chosen: false,
            default_mode: None,
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    }
}

fn before_first_model(cx: &mut TestAppContext) -> Entity<crate::model::Model> {
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(connected_before_first_model());
        m.agent.handle_intent(AgentIntent::DrawerOpened);
    });
    model
}

#[gpui::test]
fn add_project_is_available_before_a_harness_and_can_open_a_repository_and_add_a_folder(cx: &mut TestAppContext) {
    bind(cx);
    let model = before_first_model(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    win.run_until_parked();
    assert!(has(win, Role::Button, "Add project"));
    win.simulate_keystrokes("ctrl-p");
    assert!(has(win, Role::Dialog, "Projects"));
    assert!(has(
        win,
        Role::Button,
        "Open folder, Use an existing folder or repository"
    ));
    win.simulate_keystrokes("enter");
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    deliver(
        &view,
        win,
        json!({"reply":"dirs","home":"/home/person","path":"/home/person"}),
    );
    assert!(has(win, Role::TextInput, "Filter folders or enter a path"));
    win.simulate_input("/missing");
    win.simulate_keystrokes("enter");
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"project-error","message":"Folder is missing."}),
    );
    win.simulate_keystrokes("ctrl-enter");
    assert!(!model.read_with(win, |m, _| m.agent.project().saving));
    win.simulate_input("/work/Books/Part");
    assert!(has(win, Role::Button, "Go to /work/Books/Part"));
    win.simulate_keystrokes("ctrl-enter");
    assert!(!model.read_with(win, |m, _| m.agent.project().saving));
    win.simulate_keystrokes("enter");
    deliver(
        &view,
        win,
        json!({"reply":"dirs","home":"/home/person","path":"/work/Books/Part",
        "repository":"/work/Books","parent":"/work/Books"}),
    );
    assert!(has(win, Role::Button, "Repository: /work/Books"));
    win.simulate_keystrokes("enter");
    deliver(
        &view,
        win,
        json!({"reply":"dirs","home":"/home/person","path":"/work/Books","parent":"/work"}),
    );
    assert!(has(win, Role::Button, "Open this folder: /work/Books"));
    win.simulate_keystrokes("ctrl-enter");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
    deliver(&view, win, json!({"reply":"project-saved","project":"one"}));
    deliver(&view, win, projects());
    assert!(has(win, Role::Dialog, "Books"));
    assert!(has(win, Role::Label, "Primary folder: /work/Books"));
    assert!(has(win, Role::Label, "Additional folder: /docs"));
    click_drawer_control(&view, win, "project-source:add-folder");
    deliver(
        &view,
        win,
        json!({"reply":"dirs","home":"/home/person","path":"/drawings"}),
    );
    assert!(has(win, Role::Button, "Add this folder: /drawings"));
    click_drawer_control(&view, win, "project-use-folder");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
    deliver(&view, win, json!({"reply":"project-saved","project":"one"}));
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Button, "Books, /work/Books"));
    assert!(has(win, Role::Button, "Books, /other/Books"));
    click_drawer_control(&view, win, "project:two");
    assert!(has(win, Role::Label, "Primary folder: /other/Books"));
    click_drawer_control(&view, win, "project-close");
    win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
    model.read_with(win, |m, _| {
        assert!(m.agent.state().needs_first_run_card());
        assert!(!m.agent.state().harness_started());
        assert!(m.agent.state().thread().is_none());
        assert!(!m.agent.project_form_open());
    });
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Button, "New thread in Books"));
    win.simulate_keystrokes("ctrl-shift-n");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("Notes");
    win.simulate_keystrokes("enter");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Notes");
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert!(!m.agent.state().harness_started());
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn creating_a_project_keeps_the_draft_and_returns_the_keyboard_to_it(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., true, cx));
    win.simulate_resize(size(px(1080.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    win.simulate_input("Keep this");
    click_drawer_control(&view, win, "add-project");
    assert!(!has(win, Role::Button, "Add project"));
    win.simulate_keystrokes("down enter");
    win.update(|w, cx| {
        assert_eq!(view.read(cx).project_step, ProjectStep::Name);
        assert!(view.read(cx).project_name_input.focus_handle(cx).is_focused(w));
    });
    win.simulate_input("Notebook");
    assert!(has(win, Role::TextInput, "Project name"));
    assert!(has(win, Role::Label, "Create folder at ~/Projects/Notebook"));
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.project().folder, "~/Projects/Notebook");
        assert_eq!(m.agent.current_draft(), "Keep this");
        assert!(!m.agent.project().saving);
    });
    win.simulate_keystrokes("enter");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"project-error","message":"That folder exists."}),
    );
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.project().error.as_deref(), Some("That folder exists."));
        assert!(!m.agent.project().saving);
        assert_eq!(m.agent.project().name, "Notebook");
    });
    win.simulate_keystrokes("escape");
    assert!(model.read_with(win, |m, _| m.agent.project().error.is_none()));
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input(" draft");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Keep this draft");
        assert!(!m.agent.state().sending());
        assert!(m.agent.state().thread().is_none());
    });
    win.simulate_keystrokes("ctrl-p");
    assert!(model.read_with(win, |m, _| m.agent.project().panel == ProjectPanel::Add));
    win.simulate_keystrokes("tab enter");
    assert!(!model.read_with(win, |m, _| m.agent.project_form_open()));
}

#[gpui::test]
fn the_person_can_choose_no_project_and_stop_remains_reachable_above_the_folder_picker(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"first","title":"Choose a folder","cwd":"/work/Books/Notes","working":true,"project_choices":["one","two"]}
        ]}),
    );
    assert!(has(win, Role::Button, "Choose project"));
    for archived in [true, false] {
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"first","title":"Choose a folder","cwd":"/work/Books/Notes","working":true,"archived":archived,"project_choices":["one","two"]}
            ]}),
        );
        assert_eq!(has(win, Role::Button, "Choose project"), !archived);
    }
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(has(win, Role::Dialog, "Choose project"));
    assert!(has(win, Role::Button, "Books, /work/Books"));
    assert!(has(win, Role::Button, "Books, /other/Books"));
    assert!(has(win, Role::Button, "No project, Keep this thread outside projects"));
    win.simulate_keystrokes("up enter");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
    deliver(&view, win, json!({"reply":"project-saved","project":null}));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    click_drawer_control(&view, win, "choose-project");
    click_drawer_control(&view, win, "choose-project:one");
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"first","title":"Choose a folder","cwd":"/work/Books/Notes","working":true,"project":"one"}
        ]}),
    );
    deliver(&view, win, json!({"reply":"project-saved","project":"one"}));
    assert!(has(win, Role::Button, "Project Books, /work/Books"));
    click_drawer_control(&view, win, "project:one");
    win.simulate_keystrokes("enter");
    deliver(&view, win, json!({"reply":"dirs","home":"/home/person","path":"/work"}));
    assert!(has(win, Role::Button, "Stop"));
    click_drawer_control(&view, win, "stop");
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    assert!(model.read_with(win, |m, _| m.agent.project_form_open()));
}

#[gpui::test]
fn a_short_drawer_keeps_the_keyboard_row_visible_when_entering_and_leaving_long_project_lists(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut projects: Vec<_> = (0..24)
        .map(|i| json!({"id":format!("p-{i}"), "name":"Books", "primary":format!("/work/collection-{i}/Books")}))
        .collect();
    projects[23]["folders"] = json!(
        (0..12)
            .map(|i| format!("/work/collection-23/Book {i}/Chapters/Maps"))
            .collect::<Vec<_>>()
    );
    deliver(&view, win, json!({"reply":"projects","projects":projects}));
    let visible = |win: &mut VisualTestContext, control: &str| {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let bounds = frame
                .controls
                .iter()
                .find(|(id, _, _)| id == control)
                .unwrap_or_else(|| panic!("Missing {control}"))
                .1;
            assert!(
                bounds.top() >= px(0.) && bounds.bottom() <= px(480.) && bounds.right() <= px(360.),
                "{control}: {bounds:?}"
            );
            assert!(bounds.size.height >= px(24.), "{control}: {bounds:?}");
            if control != "project-use-folder" {
                let area = v.project_row.scroll.bounds();
                assert!(
                    bounds.top() >= area.top() && bounds.bottom() <= area.bottom(),
                    "{control}: {bounds:?} inside {area:?}"
                );
            }
        });
    };
    win.simulate_keystrokes("ctrl-p up");
    visible(win, "project:p-23");
    assert!(view.read_with(win, |v, _| {
        v.frame.borrow().controls.iter().all(|(id, _, _)| id != "project:p-0")
    }));
    win.simulate_keystrokes("enter");
    visible(win, "project-source:add-folder");
    win.simulate_keystrokes("up");
    visible(win, "project-terminal:p-23:12");
    win.simulate_keystrokes("up");
    visible(win, "project-files:p-23:12");
    win.simulate_keystrokes("down down down");
    visible(win, "project-new-thread:p-23");
    win.simulate_keystrokes("escape");
    visible(win, "project-source:folder");
    win.simulate_keystrokes("enter");
    let entries: Vec<_> = (0..32)
        .map(|i| json!({"name":format!("Book-{i}"), "path":format!("/work/Book-{i}")}))
        .collect();
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work","parent":"/","home":"/home/person","entries":entries}),
    );
    win.simulate_keystrokes("up");
    visible(win, "project-dir:/work/Book-31");
    visible(win, "project-use-folder");
    win.simulate_input("book-12");
    visible(win, "project-dir:/work/Book-12");
    assert!(!has(win, Role::Button, ".., up one folder"));
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().browse_loading));
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work/Book-12","parent":"/work","home":"/home/person"}),
    );
    win.simulate_input("/work/Long folder names/Several chapters/revisions/Books/Final");
    win.simulate_keystrokes("enter");
    let long = "/work/Long folder names/Several chapters/revisions/Books/Final";
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":long,"home":"/home/person","repository":"/work/Long folder names/Several chapters/revisions/Books"}),
    );
    assert!(has(win, Role::Label, &format!("Folders in {long}")));
    visible(win, "project-use-folder");
    visible(
        win,
        "project-dir:/work/Long folder names/Several chapters/revisions/Books",
    );
    win.simulate_keystrokes("tab shift-tab");
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("escape escape");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn same_named_project_rows_show_separate_paths_and_leave_a_list_open_on_return(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let rows = [
        ("first", "CrowbarOS", "/tmp/crowbar-drawer-check/Folders/CrowbarOS"),
        ("new", "drawer-proj", "/home/person/Projects/drawer-proj"),
        ("book", "Manuscript", "/tmp/crowbar-drawer-check/Folders/Manuscript"),
        (
            "other",
            "Manuscript",
            "/tmp/crowbar-drawer-check/Folders/other/Manuscript",
        ),
    ];
    let entries = rows.map(|(id, name, primary)| json!({"id":id,"name":name,"primary":primary}));
    deliver(&view, win, json!({"event":"projects","projects":entries}));
    win.simulate_keystrokes("ctrl-l");
    for path in [rows[2].2, rows[3].2] {
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Button
                    && node.label() == Some("New thread in Manuscript")
                    && node.description() == Some(path))
        );
    }
    win.simulate_keystrokes("ctrl-p");
    for (id, name, path) in rows {
        assert!(has(win, Role::Button, &format!("{name}, {path}")));
        let control = format!("project:{id}");
        assert!(
            view.read_with(win, |v, _| v
                .frame
                .borrow()
                .controls
                .iter()
                .any(|(key, _, _)| *key == control)),
            "Missing {control}"
        );
    }
    click_drawer_control(&view, win, "project:other");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent_view.lock().unwrap().inspected_project.as_deref(), Some("other"));
    });
    assert!(has(
        win,
        Role::Label,
        "Primary folder: /tmp/crowbar-drawer-check/Folders/other/Manuscript"
    ));
    click_drawer_control(&view, win, "project-close");
    win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
    model.read_with(win, |m, _| assert!(m.agent.state().list_view()));
}

#[gpui::test]
fn enter_follows_the_highlight_when_a_project_leaves_the_list(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-p up");
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"one","name":"Books","primary":"/work/Books"}]}),
    );
    win.simulate_keystrokes("enter");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.project().panel.clone()),
        ProjectPanel::Inspect("one".into())
    );
}

#[gpui::test]
fn a_folder_check_still_in_flight_keeps_creation_disabled(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-p enter escape down enter");
    win.simulate_input("Notes");
    let disabled = |win: &mut VisualTestContext| {
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some("Create folder") && node.is_disabled())
    };
    assert!(disabled(win));
    deliver(
        &view,
        win,
        json!({"reply":"dirs","home":"/home/person","path":"/home/person"}),
    );
    assert!(!disabled(win));
    win.simulate_keystrokes("enter");
    assert!(model.read_with(win, |m, _| m.agent.project().saving));
}

#[gpui::test]
fn folded_projects_start_focused_drafts_by_pointer_and_keyboard(cx: &mut TestAppContext) {
    assert!(gpui::AssetSource::load(&crate::ui::Assets, "plus").unwrap().is_some());
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Button, "New thread in Books"));
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "project-heading:one");
    assert!(has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "project-heading:one");
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "new-thread-in:one");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("a");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/work/Books"));
        assert_eq!(m.agent.current_draft(), "a");
        assert!(m.agent.state().thread().is_none());
    });
    win.simulate_keystrokes("ctrl-l right");
    assert!(has(win, Role::Button, "Inspect project Books, /work/Books"));
    win.simulate_keystrokes("left");
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    assert!(has(win, Role::Button, "New thread in Books"));
    win.simulate_keystrokes("ctrl-shift-n");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("b");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/work/Books"));
        assert_eq!(m.agent.current_draft(), "b");
        assert_eq!(m.agent.render_snapshot().unsent_threads.len(), 2);
    });
    win.simulate_keystrokes("ctrl-l down down down enter");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("c");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert_eq!(m.agent.current_draft(), "c");
    });
    win.simulate_keystrokes("ctrl-l ctrl-n");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), None);
        assert!(m.agent.current_draft().is_empty());
    });
    assert!(has(win, Role::Button, "Change destination, No project, home folder"));
}

#[gpui::test]
fn restored_drafts_keep_their_place_and_keyboard_after_a_request_without_a_harness(cx: &mut TestAppContext) {
    use crate::agent::{AgentController, AgentEffect, ThreadAction, controller::DraftArchive};

    bind(cx);
    let mut agent = AgentController::restore(DraftArchive::default(), 1);
    agent.handle_event(connected_before_first_model());
    agent.handle_event(parse_agent_event(&projects()).unwrap());
    agent.handle_intent(AgentIntent::DrawerOpened);
    for text in ["Chapter outline", "Review notes"] {
        agent.handle_intent(AgentIntent::Action(ThreadAction::NewInProject("one".into())));
        agent.handle_intent(AgentIntent::DraftChanged(text.into()));
    }
    agent.handle_intent(AgentIntent::Action(ThreadAction::New));
    agent.handle_intent(AgentIntent::DraftChanged("Home question".into()));
    let saved = agent
        .handle_intent(AgentIntent::Action(ThreadAction::List))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SaveDrafts(archive) => Some(archive),
            _ => None,
        })
        .unwrap();
    assert!(saved.valid() && saved.listed);
    let [home, second, first] = saved.drafts.as_slice() else {
        panic!("expected two project drafts and one home draft");
    };
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent = AgentController::restore((*saved).clone(), 2);
        m.agent.handle_event(connected_before_first_model());
        m.agent.handle_intent(AgentIntent::DrawerOpened);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, projects());
    assert!(control_bounds(&view, win, &home.id).is_some());
    assert!(control_bounds(&view, win, &first.id).is_none());
    assert!(control_bounds(&view, win, &second.id).is_none());
    win.simulate_keystrokes("ctrl-l right");
    assert!(control_bounds(&view, win, &first.id).is_some());
    assert!(control_bounds(&view, win, &second.id).is_some());
    win.simulate_keystrokes("down");
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    for several in [false, true] {
        deliver(&view, win, waiting_threads(several, true));
        win.simulate_keystrokes("ctrl-shift-l");
        if several {
            win.simulate_keystrokes("down enter");
        }
        deliver(&view, win, request_source("second"));
        assert!(control_bounds(&view, win, "request-back").is_some());
        if several {
            click_drawer_control(&view, win, "request-back");
        } else {
            win.simulate_keystrokes("alt-left");
        }
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    }
    deliver(&view, win, waiting_threads(false, true));
    win.simulate_keystrokes("down down enter");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("!");
    deliver(&view, win, waiting_threads(false, true));
    win.simulate_keystrokes("ctrl-l ctrl-shift-l");
    deliver(&view, win, request_source("second"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "second"
    );
    win.simulate_keystrokes("alt-left");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("x");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/work/Books"));
        assert_eq!(m.agent.current_draft(), "Review notes!x");
        assert_eq!(m.agent.render_snapshot().active_unsent.as_ref(), Some(&second.id));
        assert!(!m.agent.state().harness_started());
    });
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, &first.id);
    win.simulate_input("?");
    model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Chapter outline?"));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, &home.id);
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), None);
        assert_eq!(m.agent.current_draft(), "Home question");
        assert_eq!(m.agent.render_snapshot().unsent_threads.len(), 3);
    });
}

#[gpui::test]
fn keyboard_navigation_keeps_a_folded_projects_plus_visible_below_the_first_screen(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let projects: Vec<_> = (0..24)
        .map(|i| json!({"id":format!("p-{i}"), "name":format!("Book {i}"), "primary":format!("/work/Book {i}")}))
        .collect();
    deliver(&view, win, json!({"reply":"projects","projects":projects}));
    win.simulate_keystrokes("ctrl-l");
    let visible = |win: &mut VisualTestContext| {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let area = v.list_scroll().bounds();
            v.frame.borrow().controls.iter().any(|(id, bounds, _)| {
                id == "new-thread-in:p-23" && bounds.top() >= area.top() && bounds.bottom() <= area.bottom()
            })
        })
    };
    assert!(!visible(win));
    for _ in 0..23 {
        win.simulate_keystrokes("down down");
    }
    win.simulate_keystrokes("down");
    assert!(visible(win));
    assert!(has(win, Role::Button, "New thread in Book 23"));
    win.simulate_keystrokes("enter");
    win.simulate_input("First");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/work/Book 23"));
        assert_eq!(m.agent.current_draft(), "First");
    });
}

#[gpui::test]
fn the_destination_search_preserves_the_draft_and_distinguishes_matching_names(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., true, cx));
    win.simulate_resize(size(px(1080.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    deliver(&view, win, projects());
    assert!(has(win, Role::Button, "New thread in Books"));
    win.simulate_input("Keep this");
    click_drawer_control(&view, win, "draft-destination");
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    win.simulate_input("/OTHER");
    assert!(has(win, Role::Button, "Books, /other/Books"));
    assert!(!has(win, Role::Button, "Books, /work/Books"));
    win.simulate_keystrokes("enter");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input(" text");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert_eq!(m.agent.current_draft(), "Keep this text");
    });
    win.simulate_keystrokes("ctrl-shift-p");
    win.simulate_input("books");
    assert!(has(win, Role::Button, "Books, /other/Books"));
    assert!(has(win, Role::Button, "Books, /work/Books"));
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("/DOCS");
    assert!(has(win, Role::Button, "Books, /work/Books"));
    assert!(!has(win, Role::Button, "Books, /other/Books"));
    click_drawer_control(&view, win, "destination:one");
    model.read_with(win, |m, _| assert_eq!(m.agent.state().cwd(), Some("/work/Books")));
    win.simulate_keystrokes("ctrl-shift-p");
    click_drawer_control(&view, win, "destination:none");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), None);
        assert_eq!(m.agent.current_draft(), "Keep this text");
    });
    win.simulate_keystrokes("ctrl-shift-n");
    assert!(has(win, Role::Dialog, "New thread in…"));
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep this text"
    );
}

#[gpui::test]
fn project_folder_controls_expose_both_locations_to_keyboard_and_pointer(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_input("Keep me");
    win.simulate_keystrokes("ctrl-p down down down enter");
    for path in ["/work/Books", "/docs"] {
        for name in ["Open in Files", "Open terminal here"] {
            assert!(has(win, Role::Button, &format!("{name}, {path}")));
        }
    }
    win.simulate_keystrokes("up enter");
    model.read_with(win, |m, _| {
        assert!(m.agent.project().error.is_some());
        assert!(!m.agent.project().opening_folder);
        assert_eq!(m.agent.current_draft(), "Keep me");
    });
    win.simulate_keystrokes("escape down down down enter");
    click_drawer_control(&view, win, "project-files:one:0");
    assert!(model.read_with(win, |m, _| m.agent.project().error.is_some()));
    click_drawer_control(&view, win, "project-new-thread:one");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().draft_project().unwrap().id, "one");
        assert_eq!(m.agent.current_draft(), "");
        assert!(
            m.agent
                .render_snapshot()
                .unsent_threads
                .iter()
                .any(|row| row.text == "Keep me")
        );
    });
}

#[gpui::test]
fn the_drawer_returns_to_the_selected_threads_workspace_and_its_exact_quote_source(cx: &mut TestAppContext) {
    use crate::{
        agent::{QuoteSource, QuoteTarget, ThreadAction, controller::GlobalQuoteInput},
        compositor::{
            Client, Compositor, CompositorClient, Snapshot,
            test_support::{exchange_versions, framed, read_frame},
        },
    };
    use std::{io::Write, os::unix::net::UnixStream, sync::Arc, time::Duration};

    bind(cx);
    for keyboard in [true, false] {
        let model = new_thread_before_inventory(cx);
        let editor = |id: &str| Client {
            class: "com.crowbaros.Editor".into(),
            address: id.into(),
            title: "chapter.txt".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            connected: true,
            active: editor("0x2"),
            clients: vec![
                editor("0x1"),
                editor("0x2"),
                Client {
                    thread: Some("t-2".into()),
                    ..editor("0x3")
                },
                Client {
                    thread: Some("t-1".into()),
                    ..editor("0x4")
                },
            ],
            ..Default::default()
        };
        let (ours, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let compositor = Compositor::new(ours, None).unwrap();
        exchange_versions(&mut peer);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
            m.snapshot = snapshot.clone();
            let ctrl = &mut m.agent;
            ctrl.handle_intent(AgentIntent::DesktopSnapshot {
                snapshot,
                displays: vec![],
            });
            ctrl.handle_event(parse_agent_event(&projects()).unwrap());
            ctrl.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"t-1","title":"First","cwd":"/work/Books","project":"one"},
                    {"thread":"t-2","title":"Second","cwd":"/other/Books","project":"two"}
                ]}))
                .unwrap(),
            );
            ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
            ctrl.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"t-1","cwd":"/work/Books","turns":[]
                }))
                .unwrap(),
            );
            ctrl.handle_intent(AgentIntent::AddGlobalQuote(Box::new(GlobalQuoteInput {
                target: QuoteTarget::Thread("t-1".into()),
                preview: "Selected".into(),
                markdown: "Selected".into(),
                is_code: false,
                code_language: None,
                comment: String::new(),
                source: Some(QuoteSource {
                    app_id: Some("com.crowbaros.Editor".into()),
                    window_id: Some("0x1".into()),
                    ..Default::default()
                }),
                images: vec![],
            })));
            ctrl.handle_intent(AgentIntent::Enter);
            ctrl.handle_event(AgentEvent::Sent {
                thread: "t-1".into(),
                turn: 1,
            });
            assert_eq!(ctrl.quote_window().unwrap().id, "0x1");
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(936.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        let mut next = || {
            loop {
                let request: Value = serde_json::from_str(&read_frame(&mut peer)).unwrap();
                peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
                if request["op"] != "focus_agent" {
                    break request;
                }
            }
        };
        if keyboard {
            win.simulate_keystrokes("ctrl-shift-w");
        } else {
            click_drawer_control(&view, win, "agent-workspace");
        }
        assert_eq!(next(), json!({"op":"show_agent_workspace","thread":"t-1"}));
        if keyboard {
            win.simulate_keystrokes("ctrl-shift-j");
        } else {
            click_drawer_control(&view, win, "quote-window");
        }
        let requests = [next(), next()];
        assert!(requests.contains(&json!({"op":"focus_window","id":"0x1"})));
        assert!(requests.contains(&json!({"op":"unfocus_agent"})));
    }
}

fn control_bounds(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    key: &str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == key)
            .map(|(_, bounds, _)| *bounds)
    })
}

fn waiting_threads(first: bool, second: bool) -> Value {
    let waiting = |owner: &str, active: bool| {
        if active {
            vec![json!({"link":{"thread":owner,"turn":1,"request":"same"},"title":format!("Continue {owner}?")})]
        } else {
            Vec::new()
        }
    };
    json!({"event":"threads","threads":[
        {"thread":"parent","project":"one","title":"Parent of review","cwd":"/work/Books"},
        {"thread":"child","title":"Review chapter","waiting":first,"working":first,
            "parent":{"thread":"parent","turn":1,"group":"check","task":"child"},
            "pending":waiting("child",first)},
        {"thread":"second","project":"two","title":"Second project","waiting":second,"working":second,
            "pending":waiting("second",second)},
        {"thread":"other","title":"Other work","cwd":"/work/Books","working":true}
    ]})
}

fn request_source(owner: &str) -> Value {
    let mut reply = json!({"reply":"request-source","link":{"thread":owner,"turn":1,"request":"same"},
        "source":{"thread":owner,"title":owner,"working":true,
            "turns":[{"turn":1,"state":"working","message":"Read this chapter",
                "requests":[{"request":"same","kind":"question","title":"Question",
                    "questions":[{"id":"part","prompt":"Which part?"}]}]}]}});
    if owner == "child" {
        reply["source"]["parent"] = json!({"thread":"parent","turn":1,"group":"check","task":"child"});
    }
    reply
}

#[gpui::test]
fn identical_requests_from_same_named_threads_show_each_owner_in_the_chooser(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let threads = [("t-first", "Shared"), ("t-second", "Shared"), ("t-third", "Notes")].map(|(id, name)| {
        json!({"thread":id,"title":"Read chapter","project":"one","harness_name":name,"waiting":true,"working":true,
            "pending":[{"link":{"thread":id,"turn":1,"request":"same"},"title":"Continue?"}]})
    });
    deliver(&view, win, json!({"event":"threads","threads":threads}));
    win.simulate_keystrokes("ctrl-shift-l");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| node.label().is_some_and(|label| {
        label.contains("Continue?")
            && label.contains("Read chapter")
            && label.contains("Notes")
            && !label.contains("t-third")
    })));
    for id in ["t-first", "t-second"] {
        assert!(
            tree.nodes.iter().any(|(_, node)| node.label().is_some_and(|label| {
                label.contains("Continue?")
                    && label.contains("Read chapter")
                    && label.contains("Shared")
                    && label.contains(id)
            })),
            "{id}"
        );
    }
    win.simulate_keystrokes("down enter");
    deliver(&view, win, request_source("t-second"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "t-second"
    );
}

#[gpui::test]
fn a_request_withdrawn_as_the_count_is_pressed_leaves_the_other_choice_available(cx: &mut TestAppContext) {
    bind(cx);
    let mut archived = waiting_threads(true, true);
    archived["threads"][1]["archived"] = json!(true);
    for next in [waiting_threads(false, true), archived] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        deliver(&view, win, waiting_threads(true, true));
        win.simulate_keystrokes("ctrl-l");
        assert!(has(win, Role::Status, "2 waiting"));
        let links = model.read_with(win, |m, _| {
            crate::drawer::rows::Activity::all(m.agent.state().threads()).links
        });
        deliver(&view, win, next);
        win.update(|w, cx| view.update(cx, |v, cx| v.show_requests(&links, w, cx)));
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, n)| n.label().is_some_and(|label| label.contains("No longer waiting")))
        );
        assert!(has(win, Role::Dialog, "Waiting for you"));
        assert!(control_bounds(&view, win, "waiting:second:1:request:same").is_some());
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        win.simulate_keystrokes("enter");
        deliver(&view, win, request_source("second"));
        assert_eq!(
            model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
            "second"
        );
    }
}

#[gpui::test]
fn using_the_list_cancels_a_project_request_still_on_its_way(cx: &mut TestAppContext) {
    bind(cx);
    for action in [
        "project-heading:one",
        "thread-details:other",
        "down",
        "filter",
        "scroll",
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        deliver(&view, win, projects());
        let mut threads = waiting_threads(true, true);
        if action == "scroll" {
            threads["threads"]
                .as_array_mut()
                .unwrap()
                .extend((0..32).map(|n| json!({"thread":format!("item-{n}"),"title":format!("Work {n}")})));
        }
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-l");
        if action == "scroll" {
            for _ in 0..2 {
                click_drawer_control(&view, win, "show-more:none");
            }
        }
        click_drawer_control(&view, win, "project-waiting:two");
        if action == "down" {
            win.simulate_keystrokes("down");
        } else if action == "scroll" {
            let position = view.read_with(win, |v, _| v.list_scroll().bounds().center());
            win.simulate_mouse_move(position, None, Default::default());
            win.simulate_event(gpui::ScrollEvent {
                position,
                delta: gpui::ScrollDelta::Lines(gpui::point(0., -3.)),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            win.run_until_parked();
            view.read_with(win, |v, _| assert!(v.list_scroll().offset().y < px(0.)));
        } else {
            click_drawer_control(&view, win, action);
            if action == "filter" {
                win.simulate_input("Other");
            }
        }
        win.run_until_parked();
        let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
        deliver(&view, win, request_source("second"));
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()), "{action}");
        assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus, "{action}");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep this draft",
            "{action}"
        );
    }
}

#[gpui::test]
fn opening_the_chooser_cancels_a_project_request_still_on_its_way(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep this draft");
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "project-waiting:two");
    win.simulate_keystrokes("ctrl-shift-l");
    assert!(has(win, Role::Dialog, "Waiting for you"));
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    deliver(&view, win, request_source("second"));
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    win.simulate_keystrokes("enter");
    let position = control_bounds(&view, win, "waiting:child:1:request:same")
        .unwrap()
        .center();
    win.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(0.))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Ended,
        source: gpui::ScrollSource::Pointer,
    });
    win.run_until_parked();
    deliver(&view, win, request_source("child"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "child"
    );
    win.simulate_keystrokes("alt-left");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep this draft"
    );
}

#[gpui::test]
fn an_explicit_choice_uses_its_owning_thread_and_survives_a_withdrawal_in_the_chooser(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Working copy");
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Status, "2 waiting"));
    assert!(has(win, Role::Status, "1 working"));
    assert!(control_bounds(&view, win, "thread:parent").is_none());
    assert!(control_bounds(&view, win, "thread:child").is_none());
    assert!(control_bounds(&view, win, "thread:other").is_some());
    click_drawer_control(&view, win, "waiting");
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert!(control_bounds(&view, win, "waiting:child:1:request:same").is_some());
    assert!(control_bounds(&view, win, "waiting:second:1:request:same").is_some());
    model.read_with(win, |m, _| {
        let snapshot = m.agent_view.lock().unwrap();
        for id in [
            "close-waiting",
            "waiting:child:1:request:same",
            "waiting:second:1:request:same",
        ] {
            assert!(snapshot.controls.iter().any(|control| control.id == id), "{id}");
        }
    });
    win.simulate_keystrokes("down enter");
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    deliver(&view, win, waiting_threads(true, false));
    deliver(&view, win, request_source("second"));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert_eq!(tree.focus, focus);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|label| label.contains("No longer waiting")))
    );
    deliver(
        &view,
        win,
        json!({"event":"archived","thread":"second","archived":true}),
    );
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    win.simulate_keystrokes("enter");
    deliver(&view, win, request_source("child"));
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    win.simulate_keystrokes("escape");
    assert!(!has(win, Role::Dialog, "Waiting for you"));
    assert!(has(win, Role::Status, "1 waiting"));
    click_drawer_control(&view, win, "waiting");
    assert!(!has(win, Role::Dialog, "Waiting for you"));
    deliver(&view, win, request_source("child"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "child"
    );
    assert!(control_bounds(&view, win, "request-back").is_some());
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Working copy"
    );
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-shift-l");
    win.simulate_keystrokes("enter down");
    deliver(&view, win, request_source("child"));
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert!(model.read_with(win, |m, _| m.agent.state().thread().is_none()));
    click_drawer_control(&view, win, "waiting:second:1:request:same");
    deliver(&view, win, request_source("second"));
    assert!(!has(win, Role::Dialog, "Waiting for you"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "second"
    );
    click_drawer_control(&view, win, "request-back");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Working copy"
    );
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn back_from_a_request_restores_the_passage_and_keyboard_in_a_thread_with_an_unsent_message(cx: &mut TestAppContext) {
    bind(cx);
    let turns: Vec<_> = (1..=12)
        .map(|turn| {
            json!({"turn":turn,"message":format!("Question {turn}"),
            "state":"done","answer":"A paragraph of text that wraps across several lines. ".repeat(6)})
        })
        .collect();
    let history = json!({"reply":"resumed","thread":"parent","turns":turns});
    for width in [360., 760.] {
        let model = super::review_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(720.)));
        deliver(&view, win, history.clone());
        deliver(&view, win, projects());
        deliver(&view, win, waiting_threads(true, true));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Next paragraph");
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.scroll.active.handle.max_offset().y > px(700.));
            v.scroll.active.handle.set_offset(gpui::point(px(0.), px(-431.)));
            w.focus(&v.focus.clone(), cx);
            w.refresh();
        });
        win.run_until_parked();
        if width < 700. {
            win.simulate_keystrokes("ctrl-l");
        }
        click_drawer_control(&view, win, "waiting");
        win.simulate_keystrokes("down enter");
        deliver(&view, win, request_source("second"));
        click_drawer_control(&view, win, "request-back");
        deliver(&view, win, history.clone());
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("parent"));
            assert_eq!(agent.current_draft(), "Next paragraph");
            assert!(
                (v.scroll.active.handle.offset().y + px(431.)).abs() <= px(1.),
                "{width}"
            );
            assert!(v.focus.is_focused(w), "{width}");
        });
    }
}

#[gpui::test]
fn long_names_keep_folding_start_stop_and_details_in_reach_in_each_layout_and_theme(cx: &mut TestAppContext) {
    use crate::theme::Theme;
    bind(cx);
    let name = "The manuscript from the other side of the river, with a long title";
    let title = "Check the chapter about the bridge and the footpath through the old town";
    for theme in [Theme::Light, Theme::Dark] {
        for (width, popped) in [(360., false), (760., false), (1024., true)] {
            let model = new_thread_before_inventory(cx);
            model.update(cx, |m, _| {
                m.preferences.theme = theme;
                let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
                catalog.active = crate::theme::embedded(&m.preferences);
                crowbar_theme::typography::FontEdits {
                    interface_size: Some(crowbar_theme::typography::Size::Large),
                    ..Default::default()
                }
                .apply(&mut catalog.active.typography);
                m.themes = Some(catalog);
                m.drawer_columns.threads = std::num::NonZeroU16::new(224);
            });
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, popped, cx));
            win.simulate_resize(size(px(width), px(760.)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            deliver(
                &view,
                win,
                json!({"event":"projects","projects":[{"id":"one","name":name,"primary":"/work/Books"}]}),
            );
            deliver(
                &view,
                win,
                json!({"event":"threads","threads":[
                    {"thread":"notes","project":"one","title":title,"cwd":"/work/Notes","instance":"opencode","harness_name":"OpenCode",
                        "model":"books/writer","effort":"high","working":true,"queued":true},
                    {"thread":"review","title":"Check footnotes","state":"failed","unread":true,
                        "parent":{"thread":"notes","turn":1,"group":"check","task":"review"}},
                    {"thread":"home","title":"Unrelated","cwd":"/work/Books"}
                ]}),
            );
            win.simulate_keystrokes("ctrl-l");
            assert!(has(win, Role::Button, &format!("New thread in {name}")));
            assert!(has(win, Role::Button, "No project"));
            assert!(control_bounds(&view, win, "thread:notes").is_none());
            assert!(control_bounds(&view, win, "thread:home").is_some());
            let heading = control_bounds(&view, win, "project-heading:one").unwrap();
            let plus = control_bounds(&view, win, "new-thread-in:one").unwrap();
            assert!(
                heading.right() <= plus.left() && heading.size.width > px(54.),
                "{heading:?} {plus:?}"
            );
            win.simulate_keystrokes("right");
            let row = control_bounds(&view, win, "thread:notes").unwrap();
            let stop = control_bounds(&view, win, "stop-thread:notes").unwrap();
            let details = control_bounds(&view, win, "thread-details:notes").unwrap();
            assert!(row.size.height <= px(32.) && row.size.width > px(124.), "{row:?}");
            assert!(
                row.right() <= stop.left() && stop.right() <= details.left(),
                "{row:?} {stop:?} {details:?}"
            );
            view.read_with(win, |v, _| {
                assert!(details.right() <= v.list_scroll().bounds().right(), "{details:?}");
            });
            assert!(has(win, Role::Button, &format!("Stop {title}")));
            win.simulate_keystrokes("down down down right");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            for expected in [
                title,
                "OpenCode",
                "books/writer",
                "Effort high",
                "/work/Notes",
                "Queued",
            ] {
                assert!(
                    tree.nodes.iter().any(|(_, node)| node.label() == Some(expected)),
                    "{expected} at {width}"
                );
            }
            click_drawer_control(&view, win, "thread-details:notes");
            assert!(!has(win, Role::Label, "Effort high"));
            click_drawer_control(&view, win, "thread-details:notes");
            assert!(has(win, Role::Label, "Effort high"));
            click_drawer_control(&view, win, "stop-thread:notes");
            assert!(model.read_with(win, |m, _| m.agent.state().thread().is_none()));
            click_drawer_control(&view, win, "project-heading:one");
            assert!(control_bounds(&view, win, "thread:notes").is_none());
            click_drawer_control(&view, win, "project-heading:none");
            assert!(control_bounds(&view, win, "thread:home").is_none());
            click_drawer_control(&view, win, "new-thread-in:one");
            assert_eq!(
                model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
                Some("/work/Books".into())
            );
        }
    }
}

#[gpui::test]
fn the_counts_include_requests_beyond_the_last_visible_heading_and_outside_the_filter(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let projects: Vec<_> = (0..30)
        .map(|id| {
            json!({
                "id":format!("p-{id}"),"name":format!("Workshop {id}"),"primary":format!("/work/Workshop-{id}")
            })
        })
        .collect();
    let threads: Vec<_> = (0..600)
        .map(|id| {
            let thread = format!("notes-{id}");
            let mut row = json!({"thread":thread,"project":format!("p-{}", id % 30),"title":format!("Route {id}")});
            if id == 599 {
                row["working"] = json!(true);
                row["waiting"] = json!(true);
                row["pending"] = json!([
                    {"link":{"thread":thread,"turn":1,"request":"one"},"title":"Same question"},
                    {"link":{"thread":thread,"turn":1,"request":"two"},"title":"Same question"}
                ]);
            } else if id == 568 {
                row["working"] = json!(true);
            }
            row
        })
        .collect();
    deliver(&view, win, json!({"event":"projects","projects":projects}));
    deliver(&view, win, json!({"event":"threads","threads":threads}));
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Status, "2 waiting"));
    assert!(has(win, Role::Status, "1 working"));
    let below = control_bounds(&view, win, "project-heading:p-29").unwrap();
    view.read_with(win, |v, _| {
        assert!(below.top() > v.list_scroll().bounds().bottom());
        assert_eq!(
            v.frame
                .borrow()
                .controls
                .iter()
                .filter(|(id, _, _)| id.starts_with("thread:"))
                .count(),
            0
        );
    });
    win.simulate_keystrokes("right");
    assert!(control_bounds(&view, win, "thread:notes-0").is_some());
    click_drawer_control(&view, win, "filter");
    win.simulate_input("Route 123");
    win.run_until_parked();
    assert!(control_bounds(&view, win, "thread:notes-123").is_some());
    assert!(control_bounds(&view, win, "project-heading:p-29").is_none());
    assert!(has(win, Role::Status, "2 waiting"));
    assert!(has(win, Role::Status, "1 working"));
    win.simulate_keystrokes("ctrl-shift-l");
    for request in ["one", "two"] {
        assert!(control_bounds(&view, win, &format!("waiting:notes-599:1:request:{request}")).is_some());
    }
    for n in [1, 2] {
        assert!(has(
            win,
            Role::Button,
            &format!("Request {n} · Same question, Workshop 29 · Route 599 · Turn 1")
        ));
    }
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    assert!(control_bounds(&view, win, "thread:notes-0").is_some());
    assert!(control_bounds(&view, win, "thread:notes-123").is_none());
    win.simulate_keystrokes("ctrl-l end");
    win.run_until_parked();
    let last = control_bounds(&view, win, "new-thread-in:p-29").unwrap();
    view.read_with(win, |v, _| assert!(last.bottom() <= v.list_scroll().bounds().bottom()));
    let offset = win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.remember_list(Some(w), cx);
            v.list_scroll().offset()
        })
    });
    assert!(offset.y < px(0.));
    let (next, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1024., true, cx));
    win.simulate_resize(size(px(1024.), px(540.)));
    win.run_until_parked();
    assert!(control_bounds(&next, win, "thread:notes-0").is_some());
    next.read_with(win, |v, _| assert!(v.list_scroll().offset().y < px(0.)));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
        Some("/work/Workshop-29".into())
    );
}

#[gpui::test]
fn withdrawing_the_only_request_keeps_the_keyboard_on_its_folded_project(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, false));
    win.simulate_keystrokes("ctrl-l down enter");
    assert!(!has(win, Role::Dialog, "Waiting for you"));
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    let change = json!({"event":"thread-changes","removed":["child"],"threads":[
        {"thread":"parent","project":"one","title":"Parent of review","cwd":"/work/Books","working":true}
    ]});
    deliver(&view, win, change);
    deliver(&view, win, request_source("child"));
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    assert!(has(win, Role::Label, "1 working"));
    let idle = json!({"event":"thread-changes","removed":[],"threads":[
        {"thread":"parent","project":"one","title":"Parent of review","cwd":"/work/Books"}
    ]});
    deliver(&view, win, idle);
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    assert!(has(win, Role::Label, "1 thread"));
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
        Some("/work/Books".into())
    );
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "project-waiting:one");
    assert!(!has(win, Role::Dialog, "Waiting for you"));
    deliver(&view, win, request_source("child"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "child"
    );
}

#[gpui::test]
fn opening_settings_can_put_the_drawer_away_without_losing_the_chosen_project(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l down down shift-f10 enter");
    assert!(!has(win, Role::Menu, "Project"));
    win.update(|w, cx| view.update(cx, |v, cx| v.put_away(w, cx)));
    let mut updated = projects();
    updated["projects"][1]["start"] = json!({"instance":"opencode","model":"acme/big","effort":"high"});
    model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&updated).unwrap()));
    let (returned, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| returned.update(cx, |v, cx| v.dispatch_intent(AgentIntent::DrawerOpened, w, cx)));
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    win.simulate_keystrokes("ctrl-shift-n");
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
        Some("/other/Books".into())
    );
}

#[gpui::test]
fn project_settings_return_to_the_same_heading_or_menu_button(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l down down shift-f10");
    assert!(has(win, Role::Menu, "Project"));
    assert!(has(win, Role::MenuItem, "Project settings"));
    win.simulate_keystrokes("escape right");
    assert!(!has(win, Role::Menu, "Project"));
    assert!(has(win, Role::Button, "Inspect project Books, /other/Books"));
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    win.simulate_keystrokes("left menu down down down down down down down enter");
    assert!(!has(win, Role::Menu, "Project"));
    let take_keyboard = |win: &mut VisualTestContext| {
        win.update(|w, cx| view.update(cx, |v, cx| v.dispatch_intent(AgentIntent::TakeKeyboard, w, cx)));
        win.run_until_parked();
    };
    take_keyboard(win);
    win.simulate_keystrokes("right");
    assert!(has(win, Role::Button, "Inspect project Books, /other/Books"));
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "project-options:two");
    assert!(has(win, Role::MenuItem, "Project settings"));
    click_drawer_control(&view, win, "thread-menu:project-settings");
    take_keyboard(win);
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Menu, "Project"));
    win.simulate_keystrokes("escape ctrl-shift-n");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn picker_shows_where_a_project_drafts_choices_came_from_and_where_to_reset_them(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut list = projects();
    list["projects"][1]["start"] = json!({"instance":"opencode","model":"acme/big","effort":"high"});
    deliver(&view, win, list.clone());
    win.simulate_keystrokes("ctrl-l down down ctrl-shift-n");
    win.simulate_input("Keep this draft");
    deliver(
        &view,
        win,
        json!({"reply":"models","instance":"opencode","supported":true,
        "models":[{"id":"acme/big","name":"Big"},{"id":"acme/small","name":"Small"}],"default":"acme/small"}),
    );
    click_drawer_control(&view, win, "picker");
    assert!(has(win, Role::Label, "This project · Harness, Model, Effort"));
    assert!(has(win, Role::Label, "Lever Settings · Mode"));
    assert!(has(win, Role::Button, "Project settings"));
    click_drawer_control(&view, win, "picker-settings");
    assert!(!view.read_with(win, |v, _| v.picker_open));
    list["projects"][1]["start"] = json!({"model":"acme/missing"});
    deliver(&view, win, list);
    deliver(
        &view,
        win,
        json!({"reply":"models","instance":"opencode","supported":true,
        "models":[{"id":"acme/small","name":"Small"}],"default":"acme/small"}),
    );
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Keep this draft");
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert!(
            m.agent
                .state()
                .draft_problem()
                .is_some_and(|s| s.contains("acme/missing"))
        );
    });
    click_drawer_control(&view, win, "picker");
    assert!(has(win, Role::Label, "This project · Model"));
    assert!(has(win, Role::Label, "Lever Settings · Harness, Mode"));
    click_drawer_control(&view, win, "picker-model:acme/small");
    if !view.read_with(win, |v, _| v.picker_open) {
        click_drawer_control(&view, win, "picker");
    }
    assert!(has(win, Role::Label, "This draft · Model"));
    assert!(model.read_with(win, |m, _| m.agent.state().draft_problem().is_none()));
}
