use super::*;
use crate::agent::{CommandSender, ThreadAction, types::AgentCommand};

fn listed(view: &Entity<AgentSurface>, win: &mut VisualTestContext, path: &str) {
    deliver(
        view,
        win,
        json!({"reply":"dirs","path":path,"parent":"/home","home":"/home/person",
            "entries":[{"name":"Code","path":"/home/person/Code"}]}),
    );
}

fn parent_focused(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> bool {
    win.update(|w, cx| view.read(cx).clone_fields().parent.focus_handle(cx).is_focused(w))
}

fn tab_to_browse(win: &mut VisualTestContext) {
    win.simulate_keystrokes("tab");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
    assert_eq!(focus.label(), Some("Browse for a parent folder"));
}

#[gpui::test]
fn backing_out_of_the_browser_keeps_a_hidden_remote_and_every_other_field(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"projects","home":"/home/person","projects":[]}),
    );
    win.simulate_keystrokes("ctrl-p down down enter");
    let secret = "https://name:private@example.org/Book";
    win.simulate_input(secret);
    win.simulate_keystrokes("tab tab tab");
    win.simulate_input("Reading");
    win.simulate_keystrokes("shift-tab shift-tab ctrl-a");
    win.simulate_input("~/Writing");
    for leave in ["escape", "back"] {
        tab_to_browse(win);
        win.simulate_keystrokes("enter");
        assert!(has(win, Role::Dialog, "Choose parent folder"));
        win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
        listed(&view, win, "/home/person");
        assert!(has(win, Role::Button, "Use this folder: /home/person"));
        win.simulate_input("Co");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(!tree.nodes.iter().any(|(_, n)| {
            [n.label(), n.value()]
                .into_iter()
                .flatten()
                .any(|s| s.contains("private"))
        }));
        if leave == "escape" {
            win.simulate_keystrokes("escape");
        } else {
            click_drawer_control(&view, win, "project-back");
        }
        assert!(has(win, Role::Dialog, "Clone a Git repository"));
        assert!(has(win, Role::PasswordInput, "Git remote"));
        assert!(parent_focused(&view, win));
        view.read_with(win, |v, cx| {
            let remote = v.clone_fields().remote.read(cx);
            assert!(remote.is_masked() && remote.text() == secret);
            assert_eq!(v.clone_fields().parent.read(cx).text(), "~/Writing");
            assert_eq!(v.project_name_input.read(cx).text(), "Reading");
            assert!(!format!("{:?}", v.model.read(cx).agent.project()).contains("private"));
        });
    }
}

#[gpui::test]
fn every_new_folder_form_takes_the_browsed_parent_and_shows_the_whole_destination(cx: &mut TestAppContext) {
    bind(cx);
    for form in ["create", "make", "clone"] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| m.agent_tx = Some(tx));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(540.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(
            &view,
            win,
            json!({"reply":"projects","home":"/home/person","projects":[]}),
        );
        match form {
            "create" => win.simulate_keystrokes("ctrl-p down enter"),
            "clone" => win.simulate_keystrokes("ctrl-p down down enter"),
            _ => {
                deliver_event(
                    &view,
                    win,
                    AgentEvent::Sent {
                        thread: "t-1".into(),
                        turn: 1,
                    },
                );
                deliver_event(
                    &view,
                    win,
                    AgentEvent::Done {
                        thread: "t-1".into(),
                        turn: 1,
                    },
                );
                win.update(|w, cx| {
                    view.update(cx, |v, cx| {
                        v.action(ThreadAction::AskMakeProject, w, cx);
                        v.project_pick("new", w, cx);
                    });
                });
                win.run_until_parked();
            }
        }
        if form == "clone" {
            win.simulate_input("https://example.org/Book.git");
        } else {
            win.simulate_input("Book");
        }
        win.simulate_keystrokes("tab");
        assert!(parent_focused(&view, win), "{form}");
        let verb = if form == "clone" {
            "Clone to"
        } else {
            "Create folder at"
        };
        assert!(has(win, Role::Label, &format!("{verb} ~/Projects/Book")), "{form}");
        tab_to_browse(win);
        win.simulate_keystrokes("enter");
        listed(&view, win, "/home/person");
        win.simulate_keystrokes("down enter");
        listed(&view, win, "/home/person/Code");
        win.simulate_keystrokes("ctrl-enter");
        assert!(parent_focused(&view, win), "{form}");
        assert!(has(win, Role::Label, &format!("{verb} ~/Code/Book")), "{form}");
        let asked: Vec<_> = commands
            .try_iter()
            .filter(|cmd| matches!(cmd, AgentCommand::ListDirs { .. }))
            .collect();
        assert_eq!(asked.len(), 2, "{form}");
        if form == "clone" {
            continue;
        }
        win.simulate_keystrokes("enter");
        let sent = commands.try_iter().collect::<Vec<_>>();
        assert!(
            sent.iter().any(|cmd| match cmd {
                AgentCommand::OpenProject { path, create, .. } => form == "create" && *create && path == "~/Code/Book",
                AgentCommand::MakeProject { name, place, path, .. } =>
                    form == "make"
                        && name.as_deref() == Some("Book")
                        && place.as_deref() == Some("~/Code")
                        && path.is_none(),
                _ => false,
            }),
            "{form}"
        );
        let refused = "You cannot create folders in /home/person/Code. Choose another parent folder.";
        deliver(
            &view,
            win,
            json!({"reply":"error","code":"project-error","message":refused}),
        );
        assert!(has(win, Role::Alert, refused), "{form}");
        tab_to_browse(win);
        win.simulate_keystrokes("enter");
        assert!(!has(win, Role::Alert, refused), "{form}");
        listed(&view, win, "/home/person/Writing");
        win.simulate_keystrokes("ctrl-enter");
        assert!(has(win, Role::Label, &format!("{verb} ~/Writing/Book")), "{form}");
        assert!(!has(win, Role::Alert, refused), "{form}");
    }
}

#[gpui::test]
fn new_folder_controls_stay_apart_and_in_view_with_larger_text_in_a_narrow_drawer(cx: &mut TestAppContext) {
    bind(cx);
    let create = ["project-name", "project-parent", "project-parent-browse"].as_slice();
    let clone = [
        "project-clone-remote",
        "project-parent",
        "project-parent-browse",
        "project-name",
    ]
    .as_slice();
    for (keys, stops, last) in [
        ("ctrl-p down enter", create, "confirm-make-project"),
        ("ctrl-p down down enter", clone, "project-clone-review"),
    ] {
        for (text, height) in [(13, 720.), (20, 720.), (13, 480.), (20, 540.)] {
            let model = new_thread_before_inventory(cx);
            model.update(cx, |m, _| {
                let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
                catalog.active = crate::theme::embedded(&m.preferences);
                catalog.active.text_size = super::super::text_size(text);
                m.themes = Some(catalog);
            });
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
            win.simulate_resize(size(px(320.), px(height)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            deliver(
                &view,
                win,
                json!({"reply":"projects","home":"/home/person","projects":[]}),
            );
            win.simulate_keystrokes(keys);
            win.run_until_parked();
            let bounds = |win: &mut VisualTestContext, id: &str| {
                control_bounds(&view, win, id).unwrap_or_else(|| panic!("{id} at {text} in {height}"))
            };
            for stop in stops {
                let stop = bounds(win, stop);
                let confirm = bounds(win, last);
                assert!(stop.left() >= px(0.) && stop.right() <= px(320.), "{text} {stop:?}");
                assert!(stop.top() >= px(0.), "{text} {height} {stop:?}");
                assert!(stop.bottom() <= confirm.top(), "{text} {height} {stop:?} {confirm:?}");
                assert!(confirm.bottom() <= px(height), "{text} {height} {confirm:?}");
                win.simulate_keystrokes("tab");
                win.update(gpui::Window::simulate_next_frame);
                win.run_until_parked();
            }
            let field = bounds(win, "project-parent");
            assert!(field.size.width >= px(150.), "{text} {field:?}");
            assert!(
                !field.intersects(&bounds(win, "project-parent-browse")),
                "{text} {field:?}"
            );
        }
    }
}

fn new_folder_form<'a>(
    keys: &str,
    text: u8,
    height: f32,
    cx: &'a mut TestAppContext,
) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    let model = new_thread_before_inventory(cx);
    model.update(cx, |m, _| {
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active = crate::theme::embedded(&m.preferences);
        catalog.active.text_size = super::super::text_size(text);
        m.themes = Some(catalog);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(height)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"projects","home":"/home/person","projects":[]}),
    );
    win.simulate_keystrokes(keys);
    win.run_until_parked();
    (view, win)
}

fn settle(win: &mut VisualTestContext) {
    for _ in 0..3 {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    }
}

fn hidden_by(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) -> (gpui::Pixels, gpui::Pixels) {
    let bounds = control_bounds(view, win, id).unwrap_or_else(|| panic!("no {id}"));
    let body = view.read_with(win, |v, _| v.project_review_scroll().bounds());
    (body.top() - bounds.top(), bounds.bottom() - body.bottom())
}

fn in_view(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) {
    let hidden = hidden_by(view, win, id);
    assert!(hidden.0 <= px(0.) && hidden.1 <= px(0.), "{id} {hidden:?}");
}

#[gpui::test]
fn a_refused_clone_is_explained_in_view_beside_the_focused_field(cx: &mut TestAppContext) {
    use crowbar_actions::{ActionError, git::CloneField};

    bind(cx);
    let taken = "/home/person/Projects/Book already exists. Choose another name or open the existing folder.";
    let missing = "/home/person/Code does not exist. Choose an existing parent folder.";
    for (text, height) in [(13, 480.), (20, 540.), (20, 720.)] {
        let (view, win) = new_folder_form("ctrl-p down down enter", text, height, cx);
        win.simulate_input("https://example.org/Book.git");
        for (at, message, field, id) in [
            (CloneField::Name, taken, "Project name", "project-name"),
            (CloneField::Name, taken, "Project name", "project-name"),
            (CloneField::Parent, missing, "Parent folder", "project-parent"),
            (CloneField::Name, taken, "Project name", "project-name"),
        ] {
            win.simulate_keystrokes("enter");
            let request = view.read_with(win, |v, cx| v.model.read(cx).agent.project().checking.unwrap());
            let refusal = at.refuses(ActionError::unavailable(message));
            deliver_event(&view, win, AgentEvent::CloneChecked(request, Err(refusal)));
            settle(win);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            assert_eq!(focus.label(), Some(field), "{text} {height}");
            in_view(&view, win, id);
            in_view(&view, win, "project-clone-error");
            assert!(has(win, Role::Alert, message));
        }
        win.simulate_input("s");
        assert!(!has(win, Role::Alert, taken));
        for (edits, leave, field, id, reason) in [
            (
                [("shift-tab shift-tab ctrl-a", "Code")].as_slice(),
                "tab tab",
                "Parent folder",
                "project-parent",
                "start with ~/",
            ),
            (
                [("shift-tab shift-tab ctrl-a", "~/Code"), ("tab tab ctrl-a", "a/b")].as_slice(),
                "shift-tab shift-tab shift-tab",
                "Project name",
                "project-name",
                "single folder name",
            ),
            (
                [(
                    "shift-tab shift-tab shift-tab ctrl-a",
                    "https://name:private@example.org/Book",
                )]
                .as_slice(),
                "tab",
                "Git remote",
                "project-clone-remote",
                "without credentials",
            ),
        ] {
            win.update(|w, cx| w.focus(&view.read(cx).project_name_input.focus_handle(cx), cx));
            for (keys, input) in edits {
                win.simulate_keystrokes(keys);
                win.simulate_input(input);
            }
            win.simulate_keystrokes(leave);
            win.simulate_keystrokes("enter");
            settle(win);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            assert_eq!(focus.label(), Some(field), "{text} {height}");
            let alert = tree.nodes.iter().find(|(_, n)| n.role() == Role::Alert).unwrap();
            assert!(alert.1.label().unwrap().contains(reason), "{:?}", alert.1.label());
            in_view(&view, win, id);
            in_view(&view, win, "project-clone-error");
        }
    }
}

#[gpui::test]
fn an_unusable_parent_is_explained_under_the_parent_as_it_is_typed(cx: &mut TestAppContext) {
    bind(cx);
    let (view, win) = new_folder_form("ctrl-p down down enter", 13, 720., cx);
    win.simulate_keystrokes("tab ctrl-a");
    win.simulate_input("Code");
    for remote in ["", "https://example.org/Book.git"] {
        if !remote.is_empty() {
            win.simulate_keystrokes("shift-tab");
            win.simulate_input(remote);
        }
        settle(win);
        let hint = control_bounds(&view, win, "project-parent-hint").unwrap();
        assert!(hint.top() >= control_bounds(&view, win, "project-parent").unwrap().bottom());
        assert!(hint.bottom() <= control_bounds(&view, win, "project-name").unwrap().top());
        assert!(!has(win, Role::Label, "Clone to Code/Book"));
    }
}

#[gpui::test]
fn the_keyboard_reaches_the_whole_destination_of_a_new_folder(cx: &mut TestAppContext) {
    bind(cx);
    for (text, height) in [(13, 480.), (20, 540.)] {
        let (view, win) = new_folder_form("ctrl-p down enter", text, height, cx);
        win.simulate_input("Book");
        win.simulate_keystrokes("tab");
        settle(win);
        in_view(&view, win, "project-parent");
        in_view(&view, win, "project-destination");
        tab_to_browse(win);
        settle(win);
        in_view(&view, win, "project-parent-browse");
        in_view(&view, win, "project-destination");
        win.simulate_keystrokes("shift-tab ctrl-a");
        win.simulate_input(&format!("~/{}", "drawings/".repeat(60).trim_end_matches('/')));
        settle(win);
        in_view(&view, win, "project-parent");
        assert!(hidden_by(&view, win, "project-destination").1 > px(0.));
        for _ in 0..12 {
            win.simulate_keystrokes("pagedown");
        }
        settle(win);
        assert!(hidden_by(&view, win, "project-destination").1 <= px(0.));
        assert!(parent_focused(&view, win));
        for _ in 0..12 {
            win.simulate_keystrokes("pageup");
        }
        settle(win);
        in_view(&view, win, "project-name");
    }
}

#[gpui::test]
fn a_refused_new_folder_leaves_its_reason_and_the_focused_field_in_view(cx: &mut TestAppContext) {
    bind(cx);
    let taken = "/home/person/Projects/Book already exists. Choose another name or open the existing folder.";
    for (text, height) in [(13, 480.), (20, 540.)] {
        for (tabs, field) in [("", "project-name"), ("tab", "project-parent")] {
            let (view, win) = new_folder_form("ctrl-p down enter", text, height, cx);
            win.simulate_input("Book");
            if !tabs.is_empty() {
                win.simulate_keystrokes(tabs);
            }
            win.simulate_keystrokes("enter");
            deliver(
                &view,
                win,
                json!({"reply":"error","code":"project-error","message":taken}),
            );
            settle(win);
            assert!(has(win, Role::Alert, taken));
            in_view(&view, win, field);
        }
    }
}

#[gpui::test]
fn a_long_folder_name_stays_on_one_line_beside_its_button(cx: &mut TestAppContext) {
    bind(cx);
    let (view, win) = new_folder_form("ctrl-p down enter", 20, 720., cx);
    win.simulate_keystrokes("tab");
    tab_to_browse(win);
    win.simulate_keystrokes("enter");
    listed(&view, win, "/home/person/a-shelf-of-drawings");
    let button = control_bounds(&view, win, "project-use-folder").unwrap();
    let name = control_bounds(&view, win, "project-use-folder-name").unwrap();
    assert!(name.size.height < button.size.height, "{name:?} {button:?}");
    assert!(name.left() >= button.right() && name.right() <= px(320.));
}
