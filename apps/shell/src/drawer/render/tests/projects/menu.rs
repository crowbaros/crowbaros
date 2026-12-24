// SPDX-License-Identifier: MIT
use super::*;

fn project_menu(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    (view, win)
}

fn pin_second_project(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    let mut list = projects();
    list["projects"][1]["pinned"] = json!(true);
    list["projects"][1]["name"] = json!("Reference");
    deliver(view, win, list);
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.project().saved[0].id.clone()),
        "two"
    );
}

#[gpui::test]
fn enter_keeps_the_chosen_project_when_the_inventory_changes_order(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_keystrokes("ctrl-p up");
    pin_second_project(&view, win);
    win.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.project().panel.clone()),
        ProjectPanel::Inspect("two".into())
    );
}

#[gpui::test]
fn draft_destinations_follow_the_highlight_through_a_reorder_until_the_search_changes(cx: &mut TestAppContext) {
    for (keys, filter, expected) in [
        ("ctrl-shift-p", "", "/work/Books"),
        ("ctrl-shift-p down", "", "/other/Books"),
        ("ctrl-shift-p", "books", "/other/Books"),
        ("ctrl-shift-p down", "work", "/work/Books"),
    ] {
        let (view, win) = project_menu(cx);
        win.simulate_input("Hold this");
        win.simulate_keystrokes(keys);
        win.update(gpui::Window::simulate_next_frame);
        pin_second_project(&view, win);
        if !filter.is_empty() {
            win.simulate_input(filter);
        }
        win.simulate_keystrokes("enter");
        win.simulate_input(" here");
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().cwd(), Some(expected), "{keys}, {filter}");
            assert_eq!(agent.current_draft(), "Hold this here");
            assert!(!agent.state().sending());
        });
    }
}

#[gpui::test]
fn clearing_search_finds_the_moved_project_and_removal_highlights_no_project(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_input("Keep this note");
    win.simulate_keystrokes("ctrl-shift-p down enter");
    let mut inventory: Vec<_> = (0..24)
        .map(|i| json!({"id":format!("p{i}"),"name":"Maps","primary":format!("/work/Maps/{i}"),"pinned":true}))
        .collect();
    inventory.push(json!({"id":"two","name":"Books","primary":"/new/Books"}));
    inventory.push(json!({"id":"one","name":"Books","primary":"/work/Books"}));
    deliver(&view, win, json!({"event":"projects","projects":inventory}));
    click_drawer_control(&view, win, "choose-draft-destination");
    let highlighted = |win: &mut VisualTestContext, id: &str| {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let row = control_bounds(&view, win, &format!("destination:{id}"));
        view.read_with(win, |v, _| {
            assert_eq!(
                v.project_row.action.as_deref(),
                Some(&crate::agent::ThreadAction::SetDestination(
                    (id != "none").then(|| id.into())
                ))
            );
            let area = v.project_row.scroll.bounds();
            let row = row.unwrap_or_else(|| {
                panic!(
                    "Missing {id} at {} with offset {:?}",
                    v.project_row.index,
                    v.project_row.scroll.offset()
                )
            });
            assert!(
                row.top() >= area.top() && row.bottom() <= area.bottom(),
                "{row:?} in {area:?}"
            );
        });
    };
    highlighted(win, "two");
    win.simulate_input("maps");
    highlighted(win, "p0");
    win.simulate_keystrokes("ctrl-a backspace");
    highlighted(win, "two");
    inventory.remove(24);
    deliver(&view, win, json!({"event":"projects","projects":inventory}));
    highlighted(win, "none");
    win.simulate_keystrokes("enter");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(!agent.project_form_open());
        assert_eq!(agent.state().cwd(), None);
        assert_eq!(agent.current_draft(), "Keep this note");
        assert!(!agent.state().sending());
    });
}

#[gpui::test]
fn losing_a_filtered_destination_never_gives_enter_to_its_neighbor(cx: &mut TestAppContext) {
    let notice = "The selected project is no longer listed. Choose another.";
    for next in ["home", "down", "up", "type", "click", "return"] {
        let (view, win) = project_menu(cx);
        win.simulate_input("Keep this note");
        win.simulate_keystrokes("ctrl-shift-p");
        win.simulate_input(if next == "home" { "o" } else { "books" });
        win.simulate_keystrokes("down");
        if next == "up" {
            deliver(&view, win, json!({"event":"projects","projects":[]}));
            assert!(has(win, Role::Label, "Esc close"));
            win.simulate_keystrokes("enter");
        }
        let mut list = projects();
        list["projects"][1] = json!({"id":"three","name":"Books","primary":"/third/Books"});
        deliver(&view, win, list);
        win.simulate_keystrokes("enter enter");
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(agent.project().picking_destination(), "{next}");
            assert!(agent.state().cwd().is_none());
            assert_eq!(agent.current_draft(), "Keep this note");
            assert!(!agent.state().sending());
        });
        assert!(has(win, Role::Status, notice));
        assert!(has(win, Role::Label, "↑↓ move · Esc close"));
        let expected = match next {
            "down" => {
                win.simulate_keystrokes("down enter");
                "/work/Books"
            }
            "up" => {
                win.simulate_keystrokes("up enter");
                "/third/Books"
            }
            "type" => {
                win.simulate_keystrokes("ctrl-a");
                win.simulate_input("third");
                win.simulate_keystrokes("enter");
                "/third/Books"
            }
            "click" => {
                click_drawer_control(&view, win, "destination:one");
                "/work/Books"
            }
            "home" => {
                assert!(control_bounds(&view, win, "destination:none").is_some());
                win.simulate_keystrokes("down enter");
                "/work/Books"
            }
            _ => {
                deliver(&view, win, projects());
                assert!(!has(win, Role::Status, notice));
                win.simulate_keystrokes("enter");
                "/other/Books"
            }
        };
        win.simulate_input(" here");
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(!agent.project_form_open());
            assert_eq!(agent.state().cwd(), Some(expected), "{next}");
            assert_eq!(agent.current_draft(), "Keep this note here");
            assert!(!agent.state().sending());
        });
    }
}

#[gpui::test]
fn destination_tooltips_only_expand_a_clipped_name(cx: &mut TestAppContext) {
    for (tip, clipped) in [
        ("Tip: Books, /work/Books", false),
        (
            "Tip: A complete guide to the islands of the Pacific Northwest, /work/Books",
            true,
        ),
    ] {
        let label = tip.strip_prefix("Tip: ").unwrap();
        let (name, _) = label.split_once(", ").unwrap();
        let (view, win) = project_menu(cx);
        let mut changed = projects();
        changed["projects"][0]["name"] = json!(name);
        deliver(&view, win, changed);
        win.simulate_keystrokes("ctrl-shift-p");
        assert!(has(win, Role::Button, label));
        let row = control_bounds(&view, win, "destination:one").unwrap();
        for (y, expected) in [(row.top() + px(18.), clipped), (row.bottom() - px(15.), false)] {
            win.simulate_mouse_move(gpui::point(row.left() + px(52.), y), None, Default::default());
            show_tip(win);
            assert_eq!(win.debug_bounds(tip).is_some(), expected, "{name} at {y:?}");
        }
        win.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(win, |v, cx| v.model.read(cx).agent.state().cwd().map(str::to_owned)),
            Some("/work/Books".to_owned())
        );
    }
}

#[gpui::test]
fn releasing_a_project_action_never_picks_a_replacement_folder(cx: &mut TestAppContext) {
    for (keys, control, changing_primary) in [
        ("ctrl-p down down down enter", "project-terminal:one:1", false),
        ("ctrl-shift-p", "destination:one", true),
    ] {
        let (view, win) = project_menu(cx);
        win.simulate_resize(size(px(427.), px(920.)));
        win.simulate_input("Hold this");
        win.simulate_keystrokes(keys);
        let point = control_bounds(&view, win, control).unwrap().center();
        win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        let mut list = projects();
        if changing_primary {
            list["projects"][0]["primary"] = json!("/work/Notes");
        } else {
            list["projects"][0]["folders"] = json!(["/maps"]);
        }
        deliver(&view, win, list);
        assert!(control_bounds(&view, win, control).unwrap().contains(&point));
        win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(agent.project_form_open(), "{control}");
            assert!(agent.project().error.is_none(), "{control}");
            assert_eq!(agent.current_draft(), "Hold this");
        });
        click_drawer_control(&view, win, control);
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            if changing_primary {
                assert_eq!(agent.state().cwd(), Some("/work/Notes"));
            } else {
                assert!(agent.project().error.is_some());
            }
        });
    }
}

#[gpui::test]
fn a_folder_replaced_in_place_requires_a_new_click(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    let mut list = projects();
    list["projects"][0]["folder_identities"] = json!({"/work/Books":"1:2"});
    deliver(&view, win, list.clone());
    win.simulate_keystrokes("ctrl-shift-p");
    let point = control_bounds(&view, win, "destination:one").unwrap().center();
    win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    list["projects"][0]["folder_identities"] = json!({"/work/Books":"1:3"});
    deliver(&view, win, list);
    win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().picking_destination()));
    win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    let mut unchanged = projects();
    unchanged["projects"][0]["folder_identities"] = json!({"/work/Books":"1:3"});
    unchanged["projects"][1]["name"] = json!("Other books");
    deliver(&view, win, unchanged);
    win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().cwd(), Some("/work/Books"));
    });
}

#[gpui::test]
fn a_folder_refresh_keeps_the_chosen_app_and_path_in_view(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    let mut list = projects();
    win.simulate_keystrokes("ctrl-p down down down enter up");
    let selected = |win: &mut VisualTestContext, expected: &str| {
        win.update(gpui::Window::simulate_next_frame);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, row) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(row.label(), Some(expected), "{:?}", row.role());
    };
    selected(win, "Open terminal here, /docs");
    list["projects"][0]["folder_identities"] = json!({"/work/Books":"1:1"});
    deliver(&view, win, list.clone());
    selected(win, "Open terminal here, /docs");
    list["projects"][0]["folders"] = json!(["/one", "/two", "/three", "/four", "/docs"]);
    deliver(&view, win, list);
    selected(win, "Open terminal here, /docs");
    let bounds = control_bounds(&view, win, "project-terminal:one:5").unwrap();
    let area = view.read_with(win, |v, _| v.project_row.scroll.bounds());
    assert!(
        area.top() <= bounds.top() && bounds.bottom() <= area.bottom(),
        "{bounds:?} in {area:?}"
    );
    win.simulate_keystrokes("up");
    selected(win, "Open in Files, /docs");
}

#[gpui::test]
fn opening_a_project_under_a_parked_pointer_only_highlights_the_keyboard_target(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_resize(size(px(427.), px(920.)));
    win.simulate_keystrokes("ctrl-p down down down enter");
    let target = control_bounds(&view, win, "project-new-thread:one").unwrap().center();
    let fill = view.read_with(win, |v, cx| {
        gpui::rgb(style::popover_row_focus(v.model.read(cx).palette())).into()
    });
    let highlighted = |win: &mut VisualTestContext| {
        win.update(|w, _| {
            w.painted_quads().into_iter().any(|quad| {
                quad.bounds.contains(&target.scale(w.scale_factor())) && quad.background.as_solid() == Some(fill)
            })
        })
    };
    win.simulate_keystrokes("escape");
    win.simulate_mouse_move(target, None, Default::default());
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.action(crate::agent::ThreadAction::InspectProject("one".into()), w, cx);
        });
    });
    win.run_until_parked();
    win.simulate_mouse_move(target, None, Default::default());
    show_tip(win);
    assert!(
        control_bounds(&view, win, "project-new-thread:one")
            .unwrap()
            .contains(&target)
    );
    focus_outline(&view, win, "project-source:add-folder");
    assert!(!highlighted(win));
    let tip = "Tip: New thread in Books, /work/Books";
    assert!(win.debug_bounds(tip).is_none());
    let moved = target + gpui::point(px(4.), px(0.));
    win.simulate_mouse_move(moved, None, Default::default());
    show_tip(win);
    assert!(highlighted(win));
    assert!(win.debug_bounds(tip).is_some());
    win.simulate_keystrokes("up");
    focus_outline(&view, win, "project-terminal:one:1");
    assert!(!highlighted(win));
    win.simulate_mouse_move(moved, None, Default::default());
    show_tip(win);
    assert!(!highlighted(win));
    assert!(win.debug_bounds(tip).is_none());
}

#[gpui::test]
fn resuming_a_draft_waits_for_a_real_move_before_showing_another_tooltip(cx: &mut TestAppContext) {
    bind(cx);
    for (control, tip) in [
        ("close", "Tip: Put away the drawer (Super+L)"),
        ("add-project", "Tip: Add project (Ctrl+P)"),
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(936.)));
        win.update(|w, cx| {
            model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
            w.focus(&view.read(cx).input.focus_handle(cx), cx);
        });
        win.simulate_input("Hold this");
        let point = control_bounds(&view, win, control).unwrap().center();
        win.simulate_mouse_move(point, None, Default::default());
        show_tip(win);
        assert!(win.debug_bounds(tip).is_some(), "{control}");
        win.update(|w, cx| view.update(cx, |v, cx| v.put_away(w, cx)));
        let (returned, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(936.)));
        win.update(|w, cx| {
            model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
            returned.update(cx, |v, cx| v.dispatch_intent(AgentIntent::DrawerOpened, w, cx));
        });
        win.run_until_parked();
        assert_eq!(control_bounds(&returned, win, control).unwrap().center(), point);
        win.simulate_mouse_move(point, None, Default::default());
        win.simulate_input(" here");
        win.simulate_mouse_move(point, None, Default::default());
        show_tip(win);
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Hold this here"
        );
        assert!(win.debug_bounds(tip).is_none(), "stationary pointer opened {tip}");
        if control == "add-project" {
            win.simulate_click(point, Default::default());
            win.run_until_parked();
            assert!(model.read_with(win, |m, _| m.agent.project_form_open()));
        } else {
            win.simulate_mouse_move(point + gpui::point(px(4.), px(0.)), None, Default::default());
            show_tip(win);
            assert!(win.debug_bounds(tip).is_some());
            win.simulate_mouse_move(point, None, Default::default());
            show_tip(win);
            assert!(win.debug_bounds(tip).is_some());
        }
    }
}

#[gpui::test]
fn receiving_a_folder_list_during_a_click_does_not_open_the_replacement(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_keystrokes("ctrl-p enter");
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work","home":"/home/person","entries":[
            {"name":"Atlas","path":"/work/Atlas"}
        ]}),
    );
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().browse_loading));
    let before = "project-dir:/work/Atlas";
    let after = "project-dir:/work/Atlas/Maps";
    let point = control_bounds(&view, win, before).unwrap().center();
    win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work/Atlas","home":"/home/person","entries":[
            {"name":"Maps","path":"/work/Atlas/Maps"}
        ]}),
    );
    assert!(control_bounds(&view, win, after).unwrap().contains(&point));
    win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.project().browse_loading));
    click_drawer_control(&view, win, after);
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().browse_loading));
}

#[gpui::test]
fn a_press_before_the_folder_arrives_cannot_save_it_as_a_project(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_keystrokes("ctrl-p enter");
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work/Atlas","parent":"/work","home":"/home/person"}),
    );
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().browse_loading));
    let control = "project-use-folder";
    let point = control_bounds(&view, win, control).unwrap().center();
    win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work","parent":"/","home":"/home/person"}),
    );
    assert!(control_bounds(&view, win, control).unwrap().contains(&point));
    win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    click_drawer_control(&view, win, control);
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
}

#[gpui::test]
fn enter_follows_the_highlight_when_a_project_leaves_the_list(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_keystrokes("ctrl-p up");
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"one","name":"Books","primary":"/work/Books"}]}),
    );
    win.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.project().panel.clone()),
        ProjectPanel::Inspect("one".into())
    );
}

#[gpui::test]
fn removing_a_project_identifies_the_folder_and_starts_on_cancel(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    win.simulate_keystrokes("ctrl-l menu");
    assert!(has(win, Role::MenuItem, "Remove project…"));
    click_drawer_control(&view, win, "thread-menu:remove-project");
    assert!(has(win, Role::Label, "Remove work/Books?"));
    assert!(has(win, Role::Label, "/work/Books"));
    assert!(has(win, Role::Label, "Files and threads stay."));
    assert!(has(win, Role::MenuItem, "Remove from Lever"));
    win.simulate_keystrokes("enter");
    assert!(!has(win, Role::Menu, "Project"));
    win.simulate_keystrokes("menu down down down down down down down enter");
    assert!(has(win, Role::MenuItem, "Cancel"));
    win.simulate_keystrokes("down enter");
    assert!(!has(win, Role::Menu, "Project"));
}

#[gpui::test]
fn a_missing_project_is_only_offered_for_recovery(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    let mut list = projects();
    let mut missing = list["projects"].as_array_mut().unwrap().remove(1);
    missing["folder_identities"] = json!({"/other/Books":"1:3"});
    list["hidden"] = json!([missing]);
    deliver(&view, win, list);
    win.simulate_keystrokes("ctrl-l");
    assert!(control_bounds(&view, win, "project-options:two").is_none());
    assert!(control_bounds(&view, win, "project-options:one").is_some());
    win.simulate_keystrokes("ctrl-p");
    assert!(!has(win, Role::Button, "Books, /other/Books"));
    win.simulate_keystrokes("up enter");
    assert!(has(win, Role::Button, "Books, /other/Books"));
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Button, "Recover folder, /other/Books"));
    assert!(!has(win, Role::Button, "New thread in Books, /other/Books"));
}

#[gpui::test]
fn a_removed_project_leaves_its_threads_in_reach_without_a_stale_heading(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"kept","project":"one","title":"Keep this","cwd":"/work/Books"}
        ]}),
    );
    win.simulate_keystrokes("ctrl-l");
    assert!(control_bounds(&view, win, "project-heading:one").is_some());
    let mut list = projects();
    list["projects"].as_array_mut().unwrap().remove(0);
    deliver(&view, win, list);
    assert!(control_bounds(&view, win, "project-heading:one").is_none());
    assert!(control_bounds(&view, win, "project-heading:two").is_some());
    assert!(has(win, Role::Button, "Other threads"));
    assert!(control_bounds(&view, win, "thread:kept").is_some());
}

#[gpui::test]
fn a_hidden_choice_requires_a_fresh_selection_before_enter(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"first","title":"Shared","cwd":"/shared","project_choices":["one","two"]}]}),
    );
    win.simulate_keystrokes("ctrl-shift-p down up");
    assert!(has(win, Role::Dialog, "Choose project"));
    let mut list = projects();
    let removed = list["projects"].as_array_mut().unwrap().remove(0);
    list["hidden"] = json!([removed]);
    deliver(&view, win, list);
    win.simulate_keystrokes("enter");
    assert!(has(
        win,
        Role::Status,
        "The selected project is no longer listed. Choose another."
    ));
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    win.simulate_keystrokes("down enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
}

#[gpui::test]
fn a_hidden_project_keeps_its_recovery_button_on_existing_threads(cx: &mut TestAppContext) {
    let (view, win) = project_menu(cx);
    deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"first","title":"Kept","cwd":"/work/Books","project":"one"}]}),
    );
    let mut list = projects();
    let mut removed = list["projects"].as_array_mut().unwrap().remove(0);
    removed["folder_identities"] = json!({"/work/Books":"1:3"});
    list["hidden"] = json!([removed]);
    deliver(&view, win, list);
    assert!(has(win, Role::Button, "Project Books, /work/Books"));
    click_drawer_control(&view, win, "project:one");
    assert!(has(win, Role::Button, "Recover folder, /work/Books"));
    assert!(!has(win, Role::Button, "New thread in Books, /work/Books"));
}
