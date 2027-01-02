// SPDX-License-Identifier: MIT
mod actions;
mod archive;
mod clone;
mod decisions;
mod goals;
mod launch;
mod linked;
mod machine;
mod mark;
mod menu;
mod moves;
mod new_folder;
mod organization;
mod paired;
mod search;

use super::{click_drawer_control, drawer_test_model, new_thread_before_inventory};
use crate::{
    agent::{
        AgentEvent, AgentIntent, CommandSender, ShowGuidance, ThreadAction,
        controller::ProjectPanel,
        types::{AgentCommand, StatusInfo},
        wire::parse_agent_event,
    },
    drawer::{AgentSurface, ProjectStep, style},
};
use crowbar_actions::time_format::TimeFormat;
use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn bind(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
}

pub(super) fn deliver(view: &Entity<AgentSurface>, win: &mut VisualTestContext, message: Value) {
    deliver_event(view, win, parse_agent_event(&message).unwrap());
}

pub(super) fn deliver_event(view: &Entity<AgentSurface>, win: &mut VisualTestContext, event: AgentEvent) {
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
}

pub(super) fn show_tip(win: &mut VisualTestContext) {
    win.executor().advance_clock(std::time::Duration::from_millis(800));
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
}

pub(super) fn has(win: &mut VisualTestContext, role: Role, name: &str) -> bool {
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

fn small_project_thread(cx: &mut TestAppContext) -> Entity<crate::model::Model> {
    let model = super::child_drawer(cx);
    model.update(cx, |m, _| {
        for message in [
            json!({"event":"projects","projects":[
                {"id":"one","name":"Books","primary":"/studio/Books"},
                {"id":"two","name":"Books","primary":"/other/Books"}
            ]}),
            json!({"event":"threads","threads":[
                {"thread":"parent","project":"one","title":"Check the work","cwd":"/studio/Books"}
            ]}),
            json!({"reply":"resumed","thread":"parent","cwd":"/studio/Books","turns":[
                {"turn":1,"state":"stopped","message":"Read the note","changes":{"files":1,"incomplete":true},
                    "requests":[{"request":"ask","state":"answered","kind":"command","detail":"printf JETTY","answer":"no"}]}
            ]}),
        ] {
            m.agent.handle_event(parse_agent_event(&message).unwrap());
        }
    });
    model
}

#[test]
fn both_message_tools_icons_are_available() {
    use gpui::AssetSource;
    for icon in ["more", "chevron-up"] {
        assert!(crate::ui::Assets.load(icon).unwrap().is_some(), "missing {icon}");
    }
}

#[test]
fn a_small_screen_keeps_the_draft_and_the_last_reply_together_after_a_decision() {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    bind(&mut cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep this note");
    win.run_until_parked();
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (360., 240.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let send = control_bounds(&view, win, "send").unwrap();
        let thread = view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap());
        let field = win.debug_bounds("composer-surround").unwrap();
        assert!(
            send.bottom() <= px(height)
                && send.right() <= px(width)
                && field.bottom() <= px(height)
                && thread.size.height >= px(24.)
                && thread.bottom() <= field.top(),
            "{width} × {height}, Send {send:?}, draft {field:?}, conversation {thread:?}"
        );
    }
    win.simulate_resize(size(px(213.), px(133.)));
    win.run_until_parked();
    click_drawer_control(&view, win, "composer-tools");
    let thread = view.read_with(win, |v, _| v.frame.borrow().thread_area);
    assert!(
        thread.is_none_or(|b| b.size.height >= px(24.)),
        "partial reply {thread:?}"
    );
    let settings = win.debug_bounds("composer-model").unwrap();
    let files = control_bounds(&view, win, "reference-files").unwrap();
    let send = control_bounds(&view, win, "send").unwrap();
    assert!(
        settings.size.width >= px(32.)
            && settings.top() >= px(0.)
            && files.bottom() <= px(133.)
            && send.bottom() <= px(133.)
    );
    assert!(!settings.intersects(&files) && !files.intersects(&send));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(win.debug_bounds("composer-model").is_none());
    win.simulate_input(" here");
    win.run_until_parked();
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Keep this note here");
        assert_eq!(m.agent.state().turns().len(), 1);
    });
}

#[test]
fn a_short_thread_lands_on_the_reply_and_reveals_its_actions_by_keyboard() {
    for text_size in [14, 20] {
        check_reply_and_actions(text_size);
    }
}

fn check_reply_and_actions(text_size: u8) {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    bind(&mut cx);
    model.update(&mut cx, |m, _| {
        m.themes.as_mut().unwrap().active.text_size = super::text_size(text_size);
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","cwd":"/studio/Books","turns":[
                    {"turn":1,"state":"done","ended":2,"message":"Prepare the exhibit","answer":"The map and signs are ready. Night watch is ready."}
                ]
            }))
            .unwrap(),
        );
        m.agent.handle_intent(AgentIntent::DraftChanged("Keep the map".into()));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (342., 320.), (213., 133.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let field = win.debug_bounds("composer-surround").unwrap();
        let fade = win.debug_bounds("drawer-top-fade");
        view.read_with(win, |v, _| {
            let area = v.scroll.active.bounds();
            let frame = v.quotes.last_frame.borrow();
            let line = frame.scope_segments("md-1")[0];
            assert_eq!(line.display_text, "The map and signs are ready. Night watch is ready.");
            let rows = crate::drawer::selection::selection_rects(&line.layout, 0..line.display_text.len());
            let last = rows.last().unwrap();
            if height < 180. {
                assert!(v.scroll.active.fade_top);
                let space = (last.top() - area.top()).min(px(14.));
                assert_eq!(fade.unwrap().size.height, space, "{last:?} in {area:?}");
            }
            assert!(
                last.top() >= area.top()
                    && last.bottom() <= area.bottom()
                    && last.bottom() <= field.top()
                    && fade.is_none_or(|fade| last.top() >= fade.bottom()),
                "{width} × {height}, line {last:?}, area {area:?}, fade {fade:?}, field {field:?}"
            );
        });
    }
    for (label, id) in [
        ("More for reply 1", "message-menu:1:reply"),
        ("Copy reply", "reply-copy:1"),
    ] {
        super::focus_button(win, label);
        let target = control_bounds(&view, win, id).unwrap();
        let area = view.read_with(win, |v, _| v.scroll.active.bounds());
        assert!(
            target.top() >= area.top() && target.bottom() <= area.bottom(),
            "{label} {target:?} in {area:?}"
        );
    }
}

#[test]
fn the_smallest_header_keeps_a_long_title_on_one_line_and_exposes_its_full_name() {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    let title = "Lighthouse exhibition";
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "event":"threads","threads":[{"thread":"parent","project":"one","title":title,"cwd":"/studio/Books"}]
            }))
            .unwrap(),
        );
    });
    let (_view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    win.run_until_parked();
    assert!(has(win, Role::Heading, title));
    let name = win.debug_bounds("current-thread-title").unwrap();
    assert!(name.size.width >= px(52.) && name.size.height <= px(17.), "{name:?}");
}

#[test]
fn a_folded_request_keeps_its_heading_and_project_above_the_draft() {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    let mut request = super::asks::compact_permission(false);
    request["cwd"] = json!("/studio/Books");
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&request).unwrap());
        m.agent.handle_intent(AgentIntent::AskToggleCollapsed);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(213.), px(133.)));
    win.run_until_parked();
    let heading = control_bounds(&view, win, "pending-ask-toggle:ask").unwrap();
    let send = control_bounds(&view, win, "send").unwrap();
    let project = win.debug_bounds("thread-project-name").expect("project in view");
    assert!(
        heading.size.width >= px(180.)
            && heading.top() >= project.bottom()
            && heading.bottom() <= send.top()
            && send.bottom() <= px(133.),
        "{project:?}, {heading:?}, {send:?}"
    );
    assert!(has(win, Role::Button, "Expand Allow this command?"));
    assert!(control_bounds(&view, win, "answer:ask:once").is_none());
}

#[test]
fn a_short_request_leaves_the_thread_and_project_in_view_when_they_fit() {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    let mut request = super::asks::compact_permission(false);
    request["cwd"] = json!("/studio/Books");
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&request).unwrap())
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 240., false, cx));
    for (width, height) in [(213., 180.), (256., 224.), (340., 240.), (360., 299.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let title = win.debug_bounds("current-thread-title").expect("thread name");
        let panel = control_bounds(&view, win, "pending-ask-toggle:ask").expect("question");
        let command = win.debug_bounds("requested-command").unwrap();
        let choice = control_bounds(&view, win, "answer:ask:no").expect("reject");
        let send = control_bounds(&view, win, "send").expect("send");
        assert!(
            title.bottom() <= panel.top()
                && command.top() >= panel.bottom()
                && choice.top() >= command.bottom()
                && send.top() >= choice.bottom()
                && send.bottom() <= px(height),
            "{width} × {height}: {title:?}, {panel:?}, {command:?}, {choice:?}, {send:?}"
        );
        if height >= 224. {
            let project = win.debug_bounds("thread-project-name").expect("project name");
            assert!(
                title.bottom() <= project.top() && project.bottom() <= panel.top() && project.size.width >= px(72.),
                "{title:?}, {project:?}, {panel:?}"
            );
        }
    }
}

#[test]
fn the_smallest_project_header_keeps_its_name_between_the_icons() {
    let (mut cx, model) = super::large_text_drawer(small_project_thread);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 133., false, cx));
    win.simulate_resize(size(px(540.), px(320.)));
    win.run_until_parked();
    let full_name = win.debug_bounds("thread-project-name").unwrap().size.width;
    assert!(full_name >= px(72.));
    for width in [213., 256., 294., 320., 340., 360.] {
        win.simulate_resize(size(px(width), px(320.)));
        win.run_until_parked();
        let name = win.debug_bounds("thread-project-name").unwrap();
        let title = win.debug_bounds("current-thread-title").unwrap();
        let project = control_bounds(&view, win, "project:one").unwrap();
        let move_thread = control_bounds(&view, win, "move-thread").unwrap();
        let change = control_bounds(&view, win, "change-view").unwrap();
        assert!(
            name.size.width == full_name
                && title.size.width >= px(52.)
                && name.left() >= project.left()
                && name.right() <= project.right()
                && project.right() <= move_thread.left()
                && move_thread.right() <= change.left()
                && change.right() <= px(width),
            "{width} title {title:?}, name {name:?}, project {project:?}, move {move_thread:?}, changes {change:?}"
        );
    }
}

fn connected_before_first_model() -> AgentEvent {
    AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "test".into(),
            harness_started: false,
            harnesses: Vec::new(),
            harness_ids: Vec::new(),
            sign_in: Default::default(),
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
fn the_first_status_and_refresh_show_sign_in_without_an_instances_reply(cx: &mut TestAppContext) {
    bind(cx);
    let status = |state: &str| {
        json!({"reply":"status","version":"test","models_chosen":false,"harnesses":[{
            "id":"work","kind":"codex","name":"Work","state":state
        }]})
    };
    let pending = status("checking-sign-in");
    let Some(AgentEvent::Status(initial)) = parse_agent_event(&pending) else {
        panic!("expected a status reply");
    };
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(AgentEvent::Connected {
            status: initial,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        m.agent.handle_intent(AgentIntent::DrawerOpened);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(720.)));
    win.run_until_parked();
    for refresh in [false, true] {
        if refresh {
            deliver(&view, win, status("not-signed-in"));
            assert!(!has(win, Role::Status, "Checking sign-in…"));
            deliver(&view, win, pending.clone());
        }
        assert!(has(win, Role::Status, "Checking sign-in…"));
        assert!(!has(win, Role::Button, "Open Lever Settings"));
        assert!(!has(win, Role::Button, "Sign in"));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.not_ready().unwrap().why, "Checking sign-in…");
            assert_eq!(m.agent.render_snapshot().send_blocker(), Some("Checking sign-in…"));
        });
    }
    deliver(&view, win, status("sign-in-unknown"));
    model.read_with(win, |m, _| {
        assert!(m.agent.not_ready().unwrap().why.contains("Check harnesses"));
        assert_eq!(
            m.agent.render_snapshot().send_blocker(),
            Some("Choose Check harnesses in Lever Settings")
        );
    });
    let settled = json!({"event":"instances","instances":[{
        "id":"work","kind":"codex","name":"Work","program":"codex","enabled":true,"state":"not-signed-in"
    }]});
    deliver(&view, win, settled.clone());
    assert!(!has(win, Role::Status, "Checking sign-in…"));
    assert!(has(win, Role::Button, "Sign in"));
    deliver(&view, win, pending);
    assert!(has(win, Role::Status, "Checking sign-in…"));
    assert!(!has(win, Role::Button, "Sign in"));
    deliver(&view, win, settled);
    assert!(has(win, Role::Button, "Sign in"));
}

#[gpui::test]
fn a_matching_instance_update_keeps_the_model_source_known_at_startup(cx: &mut TestAppContext) {
    bind(cx);
    let model = before_first_model(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(720.)));
    let status = json!({"reply":"status","version":"test","models_chosen":true,"harnesses":[{
        "id":"work","kind":"codex","name":"Work","state":"checking-sign-in"
    }]});
    let checking = |id: &str| {
        json!({"event":"instances","instances":[{
            "id":id,"kind":"codex","name":"Work","program":"codex","enabled":true,"state":"checking-sign-in"
        }]})
    };
    deliver(&view, win, status);
    for id in ["work", "work", "other"] {
        deliver(&view, win, checking(id));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().needs_first_run_card(), id != "work");
        });
    }
}

#[gpui::test]
fn an_unreadable_settings_file_explains_why_setup_cannot_start(cx: &mut TestAppContext) {
    bind(cx);
    let model = before_first_model(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(720.)));
    let title = "Lever couldn’t read its settings file";
    deliver(
        &view,
        win,
        json!({"reply":"status","version":"test","harnesses":[],"settings_error":"Invalid field"}),
    );
    assert!(has(win, Role::Heading, title));
    assert!(has(win, Role::Button, "Open Lever Settings"));
    model.read_with(win, |m, _| {
        assert!(m.agent.state().needs_first_run_card());
        assert_eq!(m.agent.not_ready().unwrap().why, title);
        assert_eq!(m.agent.render_snapshot().send_blocker(), Some(title));
    });
    deliver(&view, win, json!({"event":"instances","instances":[]}));
    assert!(!has(win, Role::Heading, title));
    assert!(has(win, Role::Heading, "No harness is on"));
    assert!(has(win, Role::Button, "Open Lever Settings"));
}

#[gpui::test]
fn the_first_run_card_waits_for_sign_in_before_suggesting_setup(cx: &mut TestAppContext) {
    bind(cx);
    let model = before_first_model(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(720.)));
    let instance = |state: &str| {
        json!({"reply":"instances","instances":[{
            "id":"work","kind":"codex","name":"Work","program":"codex","enabled":true,"state":state
        }]})
    };
    for answer in ["sign-in-unknown", "not-signed-in", "signed-in"] {
        deliver(&view, win, instance("checking-sign-in"));
        assert!(!has(win, Role::Button, "Open Lever Settings"));
        assert!(!has(win, Role::Button, "Sign in"));
        assert!(has(win, Role::Status, "Checking sign-in…"));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.not_ready().unwrap().why, "Checking sign-in…");
            assert_eq!(m.agent.render_snapshot().send_blocker(), Some("Checking sign-in…"));
        });
        deliver(&view, win, instance(answer));
        assert!(!has(win, Role::Status, "Checking sign-in…"));
        assert_eq!(has(win, Role::Button, "Sign in"), answer == "not-signed-in");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().needs_first_run_card(), answer != "signed-in");
        });
        if answer == "sign-in-unknown" {
            assert!(has(win, Role::Button, "Open Lever Settings"));
        }
    }
}

#[gpui::test]
fn the_first_run_card_names_the_harness_to_sign_in_to_when_another_check_failed(cx: &mut TestAppContext) {
    bind(cx);
    let model = before_first_model(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 320., false, cx));
    win.simulate_resize(size(px(320.), px(720.)));
    deliver(
        &view,
        win,
        json!({"reply":"instances","instances":[
            {"id":"work","kind":"claude-code","name":"Work","program":"claude","enabled":true,"state":"sign-in-unknown"},
            {"id":"codex","kind":"codex","name":"Codex","program":"codex","enabled":true,"state":"not-signed-in"}
        ]}),
    );
    assert!(has(win, Role::Button, "Sign in to Codex"));
    assert!(!has(win, Role::Button, "Sign in"));
    assert!(has(win, Role::Button, "Open Lever Settings"));
}

#[gpui::test]
fn the_first_run_settings_button_opens_just_once_per_keypress(cx: &mut TestAppContext) {
    bind(cx);
    for key in ["enter", "space"] {
        let model = before_first_model(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        win.run_until_parked();
        super::focus_button(win, "Open Lever Settings");
        super::assert_settings_opens_once(&model, win, key);
    }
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
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        assert!(!has(win, Role::Button, "Choose project"));
        if !archived {
            win.update(|w, cx| {
                view.update(cx, |v, cx| {
                    v.action(crate::agent::ThreadAction::Open("first".into()), w, cx);
                });
            });
            deliver(
                &view,
                win,
                json!({"reply":"resumed","thread":"first","cwd":"/work/Books/Notes","turns":[
                    {"turn":1,"state":"working","message":"Choose a folder"}
                ]}),
            );
        }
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
fn the_project_name_opens_its_conversation_and_keeps_disclosure_and_new_thread_separate(cx: &mut TestAppContext) {
    bind(cx);
    for (width, theme) in [(360., nullkeel_light()), (760., nullkeel_dark())] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(920.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"newest","project":"one","title":"Separate work","cwd":"/work/Books"},
                {"thread":"main","project":"two","conversation":true,"title":"Index","cwd":"/other/Books"}
            ]}),
        );
        win.simulate_keystrokes("ctrl-l home enter");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_input("Check the map");
        let draft = model.read_with(win, |m, _| {
            let snap = m.agent.render_snapshot();
            assert_eq!(snap.state.cwd(), Some("/work/Books"));
            assert!(snap.state.thread().is_none());
            assert!(!snap.state.sending());
            assert!(
                snap.unsent_threads
                    .iter()
                    .any(|d| d.conversation && d.text == "Check the map")
            );
            snap.active_unsent.unwrap()
        });
        win.simulate_keystrokes("ctrl-l home right");
        assert!(control_bounds(&view, win, "thread:newest").is_some());
        click_drawer_control(&view, win, "project-disclosure:one");
        assert!(control_bounds(&view, win, "thread:newest").is_none());
        click_drawer_control(&view, win, "new-thread-in:one");
        win.simulate_input("Independent");
        model.read_with(win, |m, _| {
            assert_ne!(m.agent.render_snapshot().active_unsent, Some(draft.clone()));
            assert_eq!(m.agent.current_draft(), "Independent");
        });
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "project-heading:one");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.render_snapshot().active_unsent, Some(draft));
            assert_eq!(m.agent.current_draft(), "Check the map");
        });
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "project-heading:two");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().thread(), Some("main"));
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn a_project_conversation_shows_folder_access_before_sending_the_first_message(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"instances","instances":[
            {"kind":"codex","id":"fixture","name":"Fixture","program":"harness","enabled":true,"state":"signed-in"}
        ]}),
    );
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l home enter");
    win.simulate_input("Check the map");
    assert_send_action(win, "Check access", true, "Check folder and access · Enter");
    assert!(control_bounds(&view, win, "mode").is_none());
    win.simulate_keystrokes("enter");
    assert_send(win, false, "Checking choices for this folder…");
    let scope = model.read_with(win, |m, _| m.agent.state().catalog_scope());
    assert_eq!(scope.cwd.as_deref(), Some("/work/Books"));
    let reply = parse_agent_event(&json!({
        "reply":"models","instance":"fixture","supported":true,
        "models":[{"id":"fixture/model","name":"Fixture"}],"default":"fixture/model",
        "access_source":"project",
        "modes":[{"id":"unrestricted","name":"Full access"},{"id":"read-only","name":"Read only"}]
    }))
    .unwrap();
    deliver_event(
        &view,
        win,
        AgentEvent::Catalog {
            scope,
            instance: Some("fixture".into()),
            reply: Box::new(reply),
        },
    );
    assert!(has(win, Role::Button, "Full access · Project config.toml"));
    assert!(control_bounds(&view, win, "mode").is_some());
    assert_send(win, true, "Send message · Enter");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Check the map");
        assert!(m.agent.state().thread().is_none());
        assert!(!m.agent.state().sending());
    });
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
    click_drawer_control(&view, win, "project-disclosure:one");
    assert!(has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "project-disclosure:one");
    assert!(!has(win, Role::Button, "Inspect project Books, /work/Books"));
    click_drawer_control(&view, win, "new-thread-in:one");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    super::assert_blank_conversation(win);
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
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let settings = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Button && n.label() == Some("Open Lever Settings"))
        .count();
    assert_eq!(settings, 1);
    assert!(has(win, Role::Heading, "No harness is on"));
    assert!(control_bounds(&view, win, "open-lever-settings").is_some());
    win.simulate_keystrokes("enter");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Review notes!x");
        assert!(!m.agent.state().sending());
        assert!(
            !m.agent
                .state()
                .draft_problem()
                .unwrap()
                .contains("Choose another harness")
        );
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
                id == "new-thread-in:p-23"
                    && bounds.top() - px(2.) >= area.top()
                    && bounds.bottom() + px(2.) <= area.bottom()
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
    assert!(has(win, Role::TextInput, "Find a project by name or folder"));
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
        agent::{QuoteSource, QuoteTarget, ThreadAction},
        compositor::{
            Client, Compositor, CompositorClient, Snapshot,
            test_support::{exchange_versions, framed, read_frame},
        },
    };
    use std::{io::Write, os::unix::net::UnixStream, sync::Arc, time::Duration};

    cx.executor().allow_parking();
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
            workspace: 4,
            visiting: Some("t-2".into()),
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
            ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("t-1".into())),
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
        let desktop = |win: &mut VisualTestContext, update: fn(&mut Snapshot)| {
            model.update(win, |m, _| update(&mut m.snapshot));
            win.update(|w, _| w.refresh());
            win.run_until_parked();
        };
        let change = |win: &mut VisualTestContext| {
            if keyboard {
                win.simulate_keystrokes("ctrl-shift-w");
            } else {
                click_drawer_control(&view, win, "agent-workspace");
            }
        };
        let visit = "Go to the Agent's workspace";
        let back = "Return to workspace 4";
        assert!(has(win, Role::Button, visit));
        change(win);
        assert_eq!(next(), json!({"op":"show_agent_workspace","thread":"t-1"}));
        desktop(win, |s| s.visiting = Some("t-1".into()));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        assert!(has(win, Role::Button, back));
        assert!(!has(win, Role::Button, visit));
        if !keyboard {
            let center = control_bounds(&view, win, "agent-workspace").unwrap().center();
            win.simulate_mouse_move(center, None, Default::default());
            show_tip(win);
            assert!(win.debug_bounds("Tip: Return to workspace 4 · Ctrl+Shift+W").is_some());
            win.simulate_mouse_down(center, gpui::MouseButton::Left, Default::default());
            desktop(win, |s| s.visiting = None);
            assert!(has(win, Role::Button, visit));
            win.simulate_mouse_up(center, gpui::MouseButton::Left, Default::default());
            win.run_until_parked();
            desktop(win, |s| s.visiting = Some("t-1".into()));
        }
        change(win);
        assert_eq!(
            next(),
            json!({"op":"arrange_agent_workspace","action":"return","thread":"t-1","window":null,"workspace":4,"visiting":"t-1"})
        );
        desktop(win, |s| s.visiting = None);
        super::focus_button(win, visit);
        super::press_and_hold(win, if keyboard { "space" } else { "enter" });
        assert_eq!(next(), json!({"op":"show_agent_workspace","thread":"t-1"}));
        desktop(win, |s| s.visiting = Some("t-1".into()));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(id, node)| *id == tree.focus && node.label() == Some(back))
        );
        desktop(win, |s| s.clients.retain(|c| c.thread.as_deref() != Some("t-1")));
        assert!(has(win, Role::Button, back));
        super::press_and_hold(win, if keyboard { "enter" } else { "space" });
        assert_eq!(
            next(),
            json!({"op":"arrange_agent_workspace","action":"return","thread":"t-1","window":null,"workspace":4,"visiting":"t-1"})
        );
        desktop(win, |s| s.visiting = None);
        assert!(control_bounds(&view, win, "agent-workspace").is_none());
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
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

pub(super) fn control_bounds(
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

pub(super) fn waiting_threads(first: bool, second: bool) -> Value {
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
            "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"child"},
            "pending":waiting("child",first)},
        {"thread":"second","project":"two","title":"Second project","waiting":second,"working":second,
            "pending":waiting("second",second)},
        {"thread":"other","title":"Other work","cwd":"/work/Books","working":true}
    ]})
}

pub(super) fn request_source(owner: &str) -> Value {
    let mut reply = json!({"reply":"request-source","link":{"thread":owner,"turn":1,"request":"same"},
        "source":{"thread":owner,"title":owner,"working":true,
            "turns":[{"turn":1,"state":"working","message":"Read this chapter",
                "requests":[{"request":"same","kind":"question","title":"Question",
                    "questions":[{"id":"part","prompt":"Which part?"}]}]}]}});
    if owner == "child" {
        reply["source"]["parent"] =
            json!({"access":"files-only","thread":"parent","turn":1,"group":"check","task":"child"});
    }
    reply
}

#[gpui::test]
fn thread_list_reports_only_outstanding_activity_and_preserves_focus_when_all_withdraw(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-l");
    for mask in 0..8 {
        let waiting = mask & 1 != 0;
        let working = mask & 2 != 0;
        let queued = mask & 4 != 0;
        let mut threads = waiting_threads(waiting, false);
        threads["threads"][3]["working"] = json!(working);
        threads["threads"][3]["queued"] = json!(queued);
        deliver(&view, win, threads);
        for (show, label) in [(waiting, "waiting"), (working, "working"), (queued, "queued")] {
            assert_eq!(has(win, Role::Status, &format!("1 {label}")), show, "{mask} {label}");
            assert!(!has(win, Role::Status, &format!("0 {label}")));
        }
        assert_eq!(
            control_bounds(&view, win, "stop-all").is_some(),
            waiting || working || queued
        );
        let start = control_bounds(&view, win, "new-thread").unwrap();
        assert!(start.size.width > px(80.) && start.right() <= px(360.), "{start:?}");
    }
    deliver(&view, win, waiting_threads(true, true));
    click_drawer_control(&view, win, "waiting");
    win.simulate_keystrokes("down");
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    deliver(&view, win, waiting_threads(false, false));
    assert!(has(win, Role::Status, "No requests waiting"));
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
}

#[gpui::test]
fn the_activity_hint_cannot_cover_its_chooser_or_report_a_stale_count(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-l");
    let first = crowbar_ui::capture_window_tree(win).unwrap().focus;
    let pointer = control_bounds(&view, win, "waiting").unwrap().center();
    const TWO: &str = "Tip: Open 2 waiting requests (Ctrl+Shift+L)";
    const ONE: &str = "Tip: Open 1 waiting request (Ctrl+Shift+L)";
    win.simulate_mouse_move(pointer, None, Default::default());
    click_drawer_control(&view, win, "waiting");
    show_tip(win);
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert!(win.debug_bounds(TWO).is_none(), "the pending hint covers the chooser");
    win.simulate_keystrokes("escape");
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, first);
    win.simulate_mouse_move(pointer, None, Default::default());
    show_tip(win);
    assert!(win.debug_bounds(TWO).is_some());
    deliver(&view, win, waiting_threads(false, true));
    show_tip(win);
    assert!(win.debug_bounds(TWO).is_none(), "the hint still offers two requests");
    assert!(win.debug_bounds(ONE).is_some());
}

#[gpui::test]
fn the_list_opens_one_held_result_at_its_owner_and_forgets_it_on_release(cx: &mut TestAppContext) {
    bind(cx);
    for target in ["held", "project-held:one"] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my draft");
        deliver(&view, win, projects());
        let mut rows = waiting_threads(false, false);
        rows["threads"][3]["working"] = json!(false);
        rows["threads"][1]["state"] = json!("done");
        rows["threads"][1]["result_on_hold"] = json!(true);
        deliver(&view, win, rows.clone());
        win.simulate_keystrokes("ctrl-l");
        assert!(has(win, Role::Status, "1 on hold"));
        assert!(has(
            win,
            Role::Button,
            "Open thread with a result on hold in work/Books"
        ));
        assert!(!has(win, Role::Status, "1 waiting"));
        assert!(control_bounds(&view, win, "stop-all").is_none());
        let mut released = rows["threads"][1].clone();
        released.as_object_mut().unwrap().remove("result_on_hold");
        deliver(
            &view,
            win,
            json!({"event":"thread-changes","threads":[released],"removed":[]}),
        );
        assert!(!has(win, Role::Status, "1 on hold"));
        assert!(control_bounds(&view, win, target).is_none());
        deliver(&view, win, rows);
        if target == "held" {
            click_drawer_control(&view, win, "filter");
            win.simulate_keystrokes("tab enter");
            win.run_until_parked();
        } else {
            click_drawer_control(&view, win, target);
        }
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().thread(), Some("child"));
            assert!(
                m.agent
                    .render_snapshot()
                    .unsent_threads
                    .iter()
                    .any(|d| d.text == "Keep my draft")
            );
        });
    }
}

#[gpui::test]
fn the_hold_chooser_follows_the_owner_across_turns_until_release(cx: &mut TestAppContext) {
    bind(cx);
    for release in [false, true] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let mut rows = waiting_threads(false, false);
        for i in [1, 2] {
            rows["threads"][i]["turns"] = json!(1);
            rows["threads"][i]["result_on_hold"] = json!(true);
        }
        deliver(&view, win, rows.clone());
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "held");
        assert!(has(win, Role::Dialog, "Threads with results on hold"));
        rows["threads"][1]["turns"] = json!(2);
        rows["threads"][1]["working"] = json!(true);
        rows["threads"][1]["result_on_hold"] = json!(!release);
        deliver(&view, win, rows);
        click_drawer_control(&view, win, "held:child");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().list_view(), release);
            assert_eq!(m.agent.state().thread() == Some("child"), !release);
        });
    }
}

#[gpui::test]
fn activity_opens_one_matching_thread_even_outside_the_filter(cx: &mut TestAppContext) {
    bind(cx);
    for (kind, title) in [
        ("working", "1 working"),
        ("queued", "1 queued"),
        ("waiting", "1 waiting"),
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my draft");
        deliver(&view, win, projects());
        let mut threads = waiting_threads(false, false);
        threads["threads"][3]["working"] = json!(false);
        threads["threads"][2][kind] = json!(true);
        threads["threads"][0][kind] = json!(true);
        threads["threads"][0]["archived"] = json!(true);
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "filter");
        win.simulate_input("Other work");
        win.run_until_parked();
        assert!(has(win, Role::Status, title));
        assert!(control_bounds(&view, win, "thread:second").is_none());
        click_drawer_control(&view, win, kind);
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().thread(), Some("second"), "{kind}");
            assert!(!m.agent.state().list_view());
            assert!(
                m.agent
                    .render_snapshot()
                    .unsent_threads
                    .iter()
                    .any(|d| d.text == "Keep my draft")
            );
        });
    }
}

#[gpui::test]
fn activity_choices_preserve_the_target_when_work_finishes_and_new_work_arrives(cx: &mut TestAppContext) {
    bind(cx);
    for (kind, heading) in [("working", "Working threads"), ("queued", "Queued threads")] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(600.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(false, false);
        threads["threads"][3]["working"] = json!(false);
        for i in [1, 2] {
            threads["threads"][i][kind] = json!(true);
        }
        deliver(&view, win, threads.clone());
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "filter");
        click_drawer_control(&view, win, kind);
        assert!(has(win, Role::Dialog, heading));
        assert!(has(win, Role::Button, "Review chapter, work/Books · Parent of review"));
        win.simulate_keystrokes("end");
        let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
        threads["threads"][2][kind] = json!(false);
        threads["threads"][3][kind] = json!(true);
        deliver(&view, win, threads);
        assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
        assert!(control_bounds(&view, win, &format!("{kind}:other")).is_none());
        assert!(has(win, Role::Status, &format!("{heading} · 1")));
        win.simulate_keystrokes("enter");
        click_drawer_control(&view, win, &format!("{kind}:second"));
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        win.simulate_keystrokes("escape");
        win.update(|w, cx| assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w)));
        click_drawer_control(&view, win, kind);
        assert!(control_bounds(&view, win, &format!("{kind}:other")).is_some());
        win.simulate_keystrokes("home enter");
        assert!(!has(win, Role::Dialog, heading));
        assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("child")));
    }
}

#[gpui::test]
fn tab_reaches_lever_settings_and_a_single_key_opens_it_once(cx: &mut TestAppContext) {
    bind(cx);
    for (width, key) in [(360., "enter"), (360., "space"), (760., "enter"), (760., "space")] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep the draft");
        win.simulate_keystrokes("ctrl-l");
        click_drawer_control(&view, win, "filter");
        let focused = |win: &mut VisualTestContext| {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            tree.nodes
                .iter()
                .any(|(id, n)| *id == tree.focus && n.role() == Role::Button && n.label() == Some("Lever Settings"))
        };
        for _ in 0..24 {
            win.simulate_keystrokes("tab");
            if focused(win) {
                break;
            }
        }
        assert!(focused(win), "{width} {key}");
        super::assert_settings_opens_once(&model, win, key);
        assert!(model.read_with(win, |m, _| !m.agent.state().sending()
            && m.agent.state().thread().is_none()));
        assert!(model.read_with(win, |m, _| m.agent.current_draft() == "Keep the draft"));
    }
}

#[gpui::test]
fn the_key_that_opens_an_activity_chooser_never_takes_the_first_item(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Do not send");
    deliver(&view, win, waiting_threads(true, true));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "filter");
    win.simulate_keystrokes("tab");
    for key in ["enter", "space"] {
        super::press_and_hold(win, key);
        assert!(has(win, Role::Dialog, "Waiting for you"), "{key}");
        assert!(!model.read_with(win, |m, _| m.agent.opening_request()), "{key}");
        win.simulate_keystrokes("escape");
    }
    win.simulate_keystrokes("alt-left");
    assert!(model.read_with(win, |m, _| m.agent.current_draft() == "Do not send"));
}

#[gpui::test]
fn tab_reaches_each_global_activity_shortcut_on_the_way_to_stop_all(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut threads = waiting_threads(true, false);
    threads["threads"][2]["queued"] = json!(true);
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "filter");
    for expected in [
        "Open 1 waiting request",
        "Open 1 working thread",
        "Open 1 queued thread",
        "Stop all work",
    ] {
        win.simulate_keystrokes("tab");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(node.label(), Some(expected));
    }
}

#[gpui::test]
fn stop_all_explains_and_can_clear_a_queue_outside_the_filter(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut threads = waiting_threads(false, false);
    threads["threads"][3]["working"] = json!(false);
    threads["threads"][3]["queued"] = json!(true);
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "filter");
    win.simulate_input("No matching title");
    assert!(control_bounds(&view, win, "thread:other").is_none());
    assert!(has(win, Role::Status, "1 queued"));
    win.simulate_keystrokes("tab tab");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, stop) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(stop.label(), Some("Stop all work"));
    assert_eq!(
        stop.description(),
        Some("Stop work in all threads and clear queued messages")
    );
    assert!(!stop.is_disabled());
    let point = control_bounds(&view, win, "stop-all").unwrap().center();
    win.simulate_mouse_move(point, None, Default::default());
    show_tip(win);
    assert!(
        win.debug_bounds("Tip: Stop work in all threads and clear queued messages")
            .is_some()
    );
    assert!(!model.read_with(win, |m, _| m.agent.state().hands_stopped()));
    super::repeat_and_release(win, "enter");
    assert!(!model.read_with(win, |m, _| m.agent.state().hands_stopped()));
    super::press_and_hold(win, "enter");
    assert!(model.read_with(win, |m, _| m.agent.state().hands_stopped()));
}

#[gpui::test]
fn keyboard_navigation_survives_work_finishing_on_a_stop_control(cx: &mut TestAppContext) {
    bind(cx);
    for stop in ["Stop Other work", "Stop all work"] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let active = |running| {
            json!({"event":"threads","threads":[
                {"thread":"other","title":"Other work","working":running}
            ]})
        };
        deliver(&view, win, active(true));
        win.simulate_keystrokes("ctrl-l");
        let focused = |win: &mut VisualTestContext, disabled| {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            tree.nodes
                .iter()
                .any(|(id, n)| *id == tree.focus && n.label() == Some(stop) && n.is_disabled() == disabled)
        };
        if stop == "Stop all work" {
            for _ in 0..24 {
                if focused(win, false) {
                    break;
                }
                win.simulate_keystrokes("tab");
            }
        } else {
            win.simulate_keystrokes("down down");
        }
        assert!(focused(win, false), "{stop}");
        deliver(&view, win, active(false));
        assert!(focused(win, true), "{stop}");
        win.simulate_keystrokes("enter");
        assert!(focused(win, true), "{stop}");
        win.simulate_keystrokes("ctrl-l down down enter");
        assert!(!has(win, Role::Button, stop));
        assert!(has(win, Role::Label, "Home folder"), "{stop}");
    }
}

#[gpui::test]
fn expanded_rows_show_a_distinct_working_folder_and_keep_the_project_path_in_reach(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"root","title":"Main book","project":"one","cwd":"/work/Books"},
            {"thread":"chapter","title":"Footnotes","project":"one","cwd":"/work/Books/Chapter"},
            {"thread":"separate","title":"Cover","cwd":"/work/Books"}
        ]}),
    );
    win.simulate_keystrokes("ctrl-l tab");
    for (key, expanded) in [("enter", true), ("space", false), ("space", true)] {
        super::press_and_hold(win, key);
        assert_eq!(has(win, Role::Button, "Inspect project Books, /work/Books"), expanded);
    }
    click_drawer_control(&view, win, "thread-details:root");
    click_drawer_control(&view, win, "thread-details:chapter");
    assert!(has(win, Role::Button, "Inspect project Books, /work/Books"));
    assert!(has(win, Role::Label, "/work/Books/Chapter"));
    super::focus_button(win, "Details for Footnotes");
    for (key, expanded) in [("enter", false), ("space", true)] {
        super::press_and_hold(win, key);
        assert_eq!(has(win, Role::Label, "/work/Books/Chapter"), expanded);
    }
    assert!(!has(win, Role::Label, "/work/Books"));
    click_drawer_control(&view, win, "thread-details:separate");
    assert!(has(win, Role::Label, "/work/Books"));
    click_drawer_control(&view, win, "project-details:one");
    assert!(has(win, Role::Label, "Primary folder: /work/Books"));
}

#[gpui::test]
fn a_threads_details_show_a_one_time_wait_in_the_persons_format(cx: &mut TestAppContext) {
    use chrono::TimeZone;
    bind(cx);
    let (updates, heard) = async_channel::bounded(1);
    cx.update(|cx| crowbar_ui::time_format::install((), heard, cx));
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(600.)));
    let next = chrono::Local
        .with_ymd_and_hms(2099, 12, 5, 15, 5, 0)
        .unwrap()
        .timestamp();
    let wait = |id: &str, repeat: bool, what: &str, note: &str| json!({"wait":id,"thread":"notes","on":"time","what":what,"note":note,"repeat":repeat,"next":next,"set":1,"turns":0});
    let mut daily = wait("w-daily", true, "3:05 PM every day", "Check the backup log.");
    daily["calendar"] = json!({"hour":15,"minute":5,"weekdays":["monday","tuesday","wednesday","thursday","friday","saturday","sunday"]});
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"notes","title":"Notes","started":100}]}),
    );
    deliver(
        &view,
        win,
        json!({"reply":"waits","waits":[
            wait("w-once", false, "At 2099-12-05 15:05 UTC", "Read the report.\nSummarize the findings."),
            daily
        ]}),
    );
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "thread-details:notes");
    for (format, shown, recurring) in [
        (TimeFormat::TwelveHour, "On Sat, Dec 5 at 3:05 PM", "3:05 PM every day"),
        (TimeFormat::TwentyFourHour, "On Sat, Dec 5 at 15:05", "15:05 every day"),
    ] {
        updates.force_send(format).unwrap();
        win.run_until_parked();
        assert!(has(win, Role::Label, shown), "{shown}");
        assert!(has(win, Role::Label, recurring));
        assert!(has(win, Role::Label, "Read the report.\nSummarize the findings."));
        assert!(has(win, Role::Label, "Check the backup log."));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let bounds = |label: &str| {
            tree.nodes
                .iter()
                .find(|(_, n)| n.role() == Role::Label && n.label() == Some(label))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let one = bounds(shown);
        let note = bounds("Read the report.\nSummarize the findings.");
        let other = bounds(recurring);
        assert!(one.y1 <= note.y0 && note.y1 < other.y0);
        assert!(other.y0 - note.y1 >= 2. * (note.y0 - one.y1));

        assert!(!has(win, Role::Label, "At 2099-12-05 15:05 UTC"));
    }
}

#[gpui::test]
fn a_threads_details_say_what_its_session_was_given_without_claiming_it_was_used(cx: &mut TestAppContext) {
    bind(cx);
    for width in [360., 760.] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(900.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"chapter","title":"Footnotes","project":"one","cwd":"/work/Books","instance":"codex"}
            ]}),
        );
        let opener = "Instructions, skills and tools for this thread";
        win.simulate_keystrokes("ctrl-l right down down down right tab tab");
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(id, node)| *id == tree.focus && node.role() == Role::Button && node.label() == Some(opener)),
            "{width}"
        );
        win.simulate_keystrokes("enter");
        assert!(has(win, Role::Status, "Checking…"), "{width}");
        let source = |path: &str, state: &str| json!({"path":path,"state":state});
        let global = "global/instructions/style.md";
        let own = "project/one/instructions/project.md";
        let skill = "project/one/skills/index/SKILL.md";
        let invalid = "global/skills/check/SKILL.md";
        deliver(
            &view,
            win,
            json!({"reply":"guidance","thread":"chapter",
                "started":{"revision":"51c3a9e7".repeat(5),"changed":true,"sources":[
                    source(global, "replaced"), source("global/instructions/long.md", "too-long"),
                    source(invalid, "invalid"), source(own, "applies"), source(skill, "applies")]},
                "harnesses":[{"instance":"codex","name":"Codex","instructions":{"revision":null,"sources":[]},
                    "repository":[{"path":"/work/Books/AGENTS.md","read_by_harness":true},
                                  {"path":"/work/CLAUDE.md","read_by_harness":false}]}],
                "capabilities":{"tools":["a","b","c","d","e","f","g","h"],"unavailable":["Delegation needs a running session."],
                    "skills":[{"name":"council","description":"Ask three reviewers.","state":"missing"},
                              {"name":"crowbaros","description":"Use the OS.","state":"available"}]}}),
        );
        for said in [
            format!(
                "Instructions and skills at its last start: {global}, replaced by a more specific file. global/instructions/long.md, left out, too long together. {invalid}, couldn’t read this skill. {own}. {skill}, listed by name and description. 51c3a9e7, saved revision. Changed since. This thread gets the new version when its harness next starts"
            ),
            "Guidance files: AGENTS.md, read by the harness itself. /work/CLAUDE.md, found".into(),
            "Skills from CrowbarOS: council, unavailable, not in the harness’s skills folder. crowbaros, available"
                .into(),
            "Tools from Lever: 8 available: a, b, c, d, e, f and 2 more. Delegation needs a running session".into(),
        ] {
            assert!(has(win, Role::Label, &said), "{width}: {said}");
        }
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes.iter().any(|(id, node)| *id == tree.focus
                && node.role() == Role::Button
                && node.label() == Some("Show every skill and tool")),
            "{width}"
        );
        win.simulate_keystrokes("space");
        for said in [
            "Skills from CrowbarOS: council, unavailable, not in the harness’s skills folder. Ask three reviewers. crowbaros, available. Use the OS",
            "Tools from Lever: 8 available: a, b, c, d, e, f, g, h. Delegation needs a running session",
        ] {
            assert!(has(win, Role::Label, said), "{width}: {said}");
        }
        assert!(has(
            win,
            Role::Button,
            "Edit this project’s instructions in Lever Settings"
        ));
        assert_eq!(super::focus_button(win, opener), 1, "{width}");
        for (sources, said) in [
            (
                json!([source(own, "applies")]),
                format!(
                    "Instructions at its last start: Check the home. It still has these from an earlier start. {own}"
                ),
            ),
            (json!([]), "Instructions at its last start: Check the home".into()),
        ] {
            deliver(
                &view,
                win,
                json!({"reply":"guidance","thread":"chapter","harnesses":[],
                    "started":{"revision":null,"changed":false,"withheld":"Check the home.","sources":sources}}),
            );
            assert!(has(win, Role::Label, &said), "{width}: {said}");
        }
        win.simulate_keystrokes("enter");
        assert!(!has(win, Role::Button, "Show fewer skills and tools"));
        assert!(has(win, Role::Label, "/work/Books") || has(win, Role::Button, "Inspect project Books, /work/Books"));
    }
}

#[gpui::test]
fn open_guidance_is_checked_again_when_the_person_comes_back_to_the_drawer(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, sent) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) = cx.add_window_view(|window, cx| {
        AgentSurface::follow_activation(window, cx);
        AgentSurface::new(model, "Virtual-1".into(), 0., 760., false, cx)
    });
    win.simulate_resize(size(px(760.), px(900.)));
    let thread = json!({"thread":"chapter","title":"Footnotes","cwd":"/work/Books","instance":"codex"});
    deliver(&view, win, json!({"event":"threads","threads":[thread]}));
    let asked = || {
        let asks = |command: &AgentCommand| matches!(command, AgentCommand::Guidance { thread } if thread == "chapter");
        sent.try_iter().filter(asks).count()
    };
    let leave_and_return = |win: &mut VisualTestContext| {
        win.deactivate_window();
        win.run_until_parked();
        win.update(|w, _| w.activate_window());
        win.run_until_parked();
    };
    leave_and_return(win);
    assert_eq!(asked(), 0);
    view.update_in(win, |view, window, cx| {
        let action = ThreadAction::Guidance {
            thread: "chapter".into(),
            show: ShowGuidance::Summary,
        };
        view.dispatch_intent(AgentIntent::Action(action), window, cx);
    });
    assert_eq!(asked(), 1);
    deliver(
        &view,
        win,
        json!({"reply":"guidance","thread":"chapter","harnesses":[]}),
    );
    leave_and_return(win);
    assert_eq!(asked(), 1);
    for expanded in [true, false] {
        view.update(win, |view, cx| view.toggle_details("chapter", expanded, cx));
    }
    leave_and_return(win);
    assert_eq!(asked(), 0);
}

#[gpui::test]
fn folding_a_project_still_identifies_the_current_draft_among_matching_threads(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(600.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Notes");
    let mut threads = json!({"event":"threads","threads":[{"thread":"notes","title":"Notes","started":100}]});
    deliver(&view, win, threads.clone());
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Label, "#1"));
    click_drawer_control(&view, win, "project-heading:none");
    assert!(has(win, Role::Label, "Current · Notes #1"));
    threads["threads"][0]["title"] = json!("Archive");
    deliver(&view, win, threads);
    assert!(has(win, Role::Label, "Current · Notes"));
}

#[gpui::test]
fn matching_titles_in_one_project_identify_each_thread_and_its_actions(cx: &mut TestAppContext) {
    bind(cx);
    for width in [760., 360.] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let start = 1_800_000_005_i64;
        let mut threads = json!({"event":"threads","threads":[
            {"thread":"first","title":"Review","project":"one","cwd":"/work/Books","started":start,"working":true},
            {"thread":"second","title":"Review","project":"one","cwd":"/docs","started":start + 2,"working":true},
            {"thread":"elsewhere","title":"Review","project":"two","started":start},
            {"thread":"only","title":"Outline","project":"one","started":start}
        ]});
        deliver(&view, win, threads.clone());
        win.simulate_keystrokes("ctrl-l right");
        for (id, at, number, selector, title_selector) in [
            ("first", start, "#1", "thread-hint-first", "thread-title-first"),
            ("second", start + 2, "#2", "thread-hint-second", "thread-title-second"),
        ] {
            let time =
                crate::agent::types::format_local_second(at, crate::agent::unix_now(), TimeFormat::default()).unwrap();
            let hint = format!("Started {time}");
            assert!(has(win, Role::Label, number), "{id}: {number}");
            for action in ["Stop", "Details for"] {
                assert!(has(win, Role::Button, &format!("{action} Review {number}, {hint}")));
            }
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            assert!(tree.nodes.iter().any(|(_, node)| {
                node.role() == Role::ListItem
                    && node
                        .label()
                        .is_some_and(|name| name.starts_with("Review, ") && name.contains(&format!("{number}, {hint}")))
            }));
            let row = control_bounds(&view, win, &format!("thread:{id}")).unwrap();
            let stop = control_bounds(&view, win, &format!("stop-thread:{id}")).unwrap();
            let details = control_bounds(&view, win, &format!("thread-details:{id}")).unwrap();
            let caption = win.debug_bounds(selector).unwrap();
            assert!(row.size.height <= px(32.), "{row:?}");
            let title = win.debug_bounds(title_selector).unwrap();
            assert!(
                title.size.width >= px(40.) && (title.right() <= caption.left() || caption.right() <= title.left()),
                "{width}: {title:?} {caption:?}"
            );
            assert!(row.right() <= stop.left() && stop.right() + px(8.) <= details.left());
            assert!(
                row.contains(&caption.center()) && caption.right() <= row.right() && caption.bottom() <= row.bottom(),
                "{row:?} {caption:?}"
            );
            click_drawer_control(&view, win, &format!("thread-details:{id}"));
            let opened = win.debug_bounds(selector).unwrap();
            assert!(
                opened.top() < row.bottom() && opened.size.width == caption.size.width,
                "{width}: {caption:?} {opened:?}"
            );
            assert!(has(win, Role::Label, number));
            assert!(has(win, Role::Button, &format!("Stop Review {number}, {hint}")));
            assert!(has(win, Role::Label, "Review"));
            assert!(has(win, Role::Label, &hint));
            assert_eq!(control_bounds(&view, win, &format!("stop-thread:{id}")), Some(stop));
            assert_eq!(
                control_bounds(&view, win, &format!("thread-details:{id}")),
                Some(details)
            );
            click_drawer_control(&view, win, &format!("thread-details:{id}"));
        }
        assert!(has(win, Role::Button, "Details for Outline"));
        model.read_with(win, |m, _| {
            let snapshot = m.agent.render_snapshot();
            let mut matches = crate::drawer::rows::groups(&snapshot, "/docs");
            let group = matches.pop().unwrap();
            assert!(matches.is_empty());
            assert_eq!(group.threads.len(), 1);
            assert_eq!(
                group
                    .title_hints(start, TimeFormat::default())
                    .get("second")
                    .map(|hint| hint.number),
                Some(2)
            );
        });
        click_drawer_control(&view, win, "filter");
        win.simulate_input("/docs");
        assert!(win.debug_bounds("thread-hint-first").is_none());
        assert!(win.debug_bounds("thread-hint-second").is_some());
        win.simulate_keystrokes("ctrl-a backspace");
        threads["threads"][1]["title"] = json!("Plan");
        deliver(&view, win, threads);
        assert!(has(win, Role::Button, "Stop Review"));
        assert!(win.debug_bounds("thread-hint-first").is_none());
    }
}

#[gpui::test]
fn drafts_and_saved_threads_align_their_status_and_details_as_work_changes(cx: &mut TestAppContext) {
    bind(cx);
    for width in [360., 760.] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        deliver(&view, win, waiting_threads(false, false));
        win.simulate_keystrokes("ctrl-l");
        let draft = model.read_with(win, |m, _| m.agent.render_snapshot().unsent_threads[0].id.clone());
        for field in ["working", "queued", "unread"] {
            let mut threads = waiting_threads(false, false);
            threads["threads"][3]["working"] = json!(false);
            threads["threads"][3][field] = json!(true);
            deliver(&view, win, threads);
            let position = |win: &mut VisualTestContext, row: &str, id: &str| {
                let main = control_bounds(&view, win, row).unwrap();
                let details = control_bounds(&view, win, &format!("thread-details:{id}")).unwrap();
                (main.left(), main.right(), details.left(), details.right())
            };
            assert_eq!(
                position(win, &draft, &draft),
                position(win, "thread:other", "other"),
                "{width} {field}"
            );
            assert!(control_bounds(&view, win, &format!("stop-thread:{draft}")).is_none());
            assert_eq!(
                control_bounds(&view, win, "stop-thread:other").is_some(),
                field != "unread"
            );
        }
    }
}

#[gpui::test]
fn a_narrow_sidebar_leaves_room_for_the_project_name_and_request_shortcut(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 760., false, cx));
    win.simulate_resize(size(px(760.), px(720.)));
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, false));
    let heading = control_bounds(&view, win, "project-heading:one").unwrap();
    let request = control_bounds(&view, win, "project-waiting:one").unwrap();
    let add = control_bounds(&view, win, "new-thread-in:one").unwrap();
    let disclosure = control_bounds(&view, win, "project-disclosure:one").unwrap();
    let options = control_bounds(&view, win, "project-options:one").unwrap();
    assert!(request.right() <= options.left() && options.top() >= heading.bottom());
    assert!(
        heading.size.width >= px(128.) && heading.right() <= disclosure.left() && disclosure.right() <= add.left(),
        "{heading:?}"
    );
    assert!(
        request.top() >= heading.bottom() && request.right() <= add.right(),
        "{request:?}"
    );
    assert!(has(win, Role::Button, "Open 1 waiting request in work/Books"));
    assert!(has(win, Role::Status, "1 waiting"));
    assert!(has(win, Role::Label, "1 waiting here"));
    assert!(has(win, Role::Button, "Open 1 waiting request"));
}

#[gpui::test]
fn folded_activity_counts_only_open_work_in_the_named_project(cx: &mut TestAppContext) {
    bind(cx);
    for kind in ["working", "queued"] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(680.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(false, false);
        threads["threads"][1]["result_on_hold"] = json!(true);
        for i in [0, 1, 2] {
            threads["threads"][i][kind] = json!(true);
        }
        deliver(&view, win, threads.clone());
        win.simulate_keystrokes("ctrl-l");
        assert!(has(win, Role::Button, &format!("Open 2 {kind} threads in work/Books")));
        assert!(has(win, Role::Status, "1 on hold"));
        assert!(has(win, Role::Button, &format!("Open 1 {kind} thread in other/Books")));
        click_drawer_control(&view, win, &format!("project-{kind}:one"));
        assert!(control_bounds(&view, win, &format!("{kind}:child")).is_some());
        assert!(control_bounds(&view, win, &format!("{kind}:parent")).is_some());
        assert!(control_bounds(&view, win, &format!("{kind}:second")).is_none());
        win.simulate_keystrokes("escape down");
        let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
        for i in [0, 1] {
            threads["threads"][i][kind] = json!(false);
        }
        deliver(&view, win, threads);
        assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
        win.simulate_keystrokes("enter");
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        click_drawer_control(&view, win, &format!("project-{kind}:two"));
        assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("second")));
    }
}

#[gpui::test]
fn concurrent_counts_keep_their_full_labels_and_leave_stop_in_place_in_the_narrow_sidebar(cx: &mut TestAppContext) {
    bind(cx);
    for width in [360., 428., 750., 760.] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_keystrokes("ctrl-l");
        let mut widths = [None; 3];
        let mut stop = None;
        for mask in [1u8, 2, 4, 3, 5, 6, 7] {
            let mut threads = waiting_threads(mask & 1 != 0, false);
            threads["threads"][3]["working"] = json!(mask & 2 != 0);
            threads["threads"][3]["queued"] = json!(mask & 4 != 0);
            deliver(&view, win, threads);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let area = view.read_with(win, |v, _| v.list_scroll().bounds());
            let filter = win.debug_bounds("thread-filter").unwrap();
            let first = ["waiting", "working", "queued"][mask.trailing_zeros() as usize];
            let count = control_bounds(&view, win, first).unwrap();
            assert_eq!(
                count.left(),
                filter.left() + px(1.),
                "{width} {mask}: {filter:?} {count:?}"
            );
            let control = control_bounds(&view, win, "stop-all").unwrap();
            assert_eq!(*stop.get_or_insert(control), control, "width {width}, mask {mask}");
            assert_eq!(
                control.right(),
                filter.right() + px(7.),
                "{width} {mask}: {filter:?} {control:?}"
            );
            if style::layout_for(width) == style::Layout::Single {
                let add = control_bounds(&view, win, "add-project").unwrap();
                assert_eq!(add.right(), control.right());
            }
            for (index, label) in ["1 waiting", "1 working", "1 queued"].into_iter().enumerate() {
                if mask & (1 << index) == 0 {
                    continue;
                }
                let bounds = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Status && node.label() == Some(label))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                assert_eq!(
                    *widths[index].get_or_insert(bounds.width()),
                    bounds.width(),
                    "{width} {mask} {label}"
                );
                assert!(bounds.x0 >= 0. && bounds.x1 <= scale * f64::from(f32::from(area.right())));
                assert!(
                    bounds.y1 <= scale * f64::from(f32::from(area.top())),
                    "{label}: {bounds:?} {area:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn stopping_a_request_never_counts_the_withdrawn_command_as_running(cx: &mut TestAppContext) {
    bind(cx);
    for all in [false, true] {
        for summary_first in [false, true] {
            let model = new_thread_before_inventory(cx);
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
            win.simulate_resize(size(px(360.), px(720.)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            let mut threads = json!({"event":"threads","threads":[
                {"thread":"check","title":"Check","turns":1,"working":true,"waiting":true,
                 "pending":[{"link":{"thread":"check","turn":1,"request":"one"},"title":"Read?"}]},
                {"thread":"other","title":"Other","turns":3,"working":true}
            ]});
            deliver(&view, win, threads.clone());
            deliver(
                &view,
                win,
                json!({"event":"activity","working":["check","other"],"waiting":["check"]}),
            );
            win.simulate_keystrokes("ctrl-l");
            assert!(has(win, Role::Status, "1 waiting"));
            let stop = if all { "stop-all" } else { "stop-thread:check" };
            click_drawer_control(&view, win, stop);
            threads["threads"][0]["waiting"] = json!(false);
            threads["threads"][0]["pending"] = json!([]);
            let update = json!({"event":"activity","working":["check","other"],"waiting":[]});
            let events = if summary_first {
                [threads.clone(), update]
            } else {
                [update, threads.clone()]
            };
            for event in events {
                deliver(&view, win, event);
                assert!(has(win, Role::Status, if all { "2 stopping" } else { "1 stopping" }));
                assert_eq!(has(win, Role::Status, "1 working"), !all);
                assert!(!has(win, Role::Status, "2 working"));
                assert!(has(win, Role::Button, "Stop Check"));
                assert_eq!(model.read_with(win, |m, _| m.agent.stopping()), all);
                let tree = crowbar_ui::capture_window_tree(win).unwrap();
                assert!(tree.nodes.iter().any(|(_, node)| {
                    node.role() == Role::ListItem
                        && node
                            .label()
                            .is_some_and(|s| s.starts_with("Check, ") && s.ends_with(", stopping"))
                }));
            }
            click_drawer_control(&view, win, "project-heading:none");
            assert!(has(
                win,
                Role::Button,
                if all {
                    "Open 2 stopping threads in No project"
                } else {
                    "Open 1 working thread in No project"
                }
            ));
            deliver(&view, win, json!({"event":"activity","working":["other"],"waiting":[]}));
            assert!(!has(win, Role::Status, "2 working"));
            threads["threads"][0] = json!({"thread":"check","title":"Check","turns":1,"state":"stopped"});
            deliver(&view, win, threads.clone());
            assert_eq!(has(win, Role::Status, "1 stopping"), all);
            threads["threads"][1]["turns"] = json!(4);
            deliver(&view, win, threads);
            assert!(has(win, Role::Status, "1 working"));
            assert!(!has(win, Role::Status, "1 stopping"));
        }
    }
}

#[gpui::test]
fn a_turn_reports_stopping_until_a_fresh_request_or_an_outcome_arrives(cx: &mut TestAppContext) {
    bind(cx);
    let model = super::child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","working":true,
        "turns":[{"turn":1,"message":"Read the notes","state":"working"}]}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Notes","turns":1,"working":true}
        ]}),
    );
    assert!(has(win, Role::Status, "Working…"));
    click_drawer_control(&view, win, "stop");
    assert!(has(win, Role::Status, "Stopping"));
    assert!(!has(win, Role::Status, "Working…"));
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Status, "1 stopping"));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Notes","turns":1,"working":true,"waiting":true,
             "pending":[{"link":{"thread":"parent","turn":1,"request":"new"},"title":"Read?"}]}
        ]}),
    );
    assert!(!has(win, Role::Status, "1 stopping"));
    assert!(has(win, Role::Status, "1 waiting"));
    assert!(has(win, Role::Button, "Open 1 waiting request"));
}

#[gpui::test]
fn stopping_a_parent_tracks_the_attached_work_and_releases_a_new_request_on_first_sight(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, waiting_threads(true, false));
    deliver(
        &view,
        win,
        json!({"event":"activity","working":["other","child"],"waiting":["child"]}),
    );
    win.simulate_keystrokes("ctrl-l right");
    click_drawer_control(&view, win, "stop-thread:parent");
    assert!(has(win, Role::Status, "1 stopping"));
    assert!(has(win, Role::Status, "1 working"));
    click_drawer_control(&view, win, "thread-details:parent");
    assert!(has(win, Role::Label, "1 task stopping"));
    deliver(&view, win, json!({"event":"activity","working":["other"],"waiting":[]}));
    assert!(has(win, Role::Status, "1 stopping"));
    let mut replacement = waiting_threads(true, false);
    replacement["threads"][1]["pending"][0]["link"]["request"] = json!("next");
    deliver(&view, win, replacement);
    assert!(has(win, Role::Status, "1 waiting"));
    assert!(!has(win, Role::Status, "1 stopping"));
    assert!(has(win, Role::Label, "1 task waiting"));
    assert!(has(win, Role::Button, "Stop Parent of review"));
}

#[gpui::test]
fn stop_all_remains_available_when_every_live_thread_waits_for_an_answer(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut threads = waiting_threads(true, true);
    threads["threads"][3]["working"] = json!(false);
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Status, "2 waiting"));
    assert!(!has(win, Role::Status, "0 working"));
    assert!(control_bounds(&view, win, "stop-all").is_some());
}

#[gpui::test]
fn the_request_chooser_uses_the_same_project_as_the_list_for_an_attached_side(cx: &mut TestAppContext) {
    bind(cx);
    for (independent, archived, source) in [
        (false, false, "work/Books · Parent of review › Review chapter"),
        (true, false, "other/Books · Review chapter"),
        (false, true, "other/Books · Review chapter"),
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(true, true);
        threads["threads"][0]["archived"] = json!(archived);
        let child = &mut threads["threads"][1];
        child.as_object_mut().unwrap().remove("parent");
        child["project"] = json!("two");
        child["side"] = json!({"thread":"parent","turn":1,"independent":independent,"context":"handoff"});
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-l");
        let (owner, count) = if independent || archived {
            ("two", 2)
        } else {
            ("one", 1)
        };
        assert_eq!(
            model.read_with(win, |m, _| {
                crate::drawer::rows::groups(&m.agent.render_snapshot(), "")
                    .iter()
                    .find(|g| g.id == Some(owner))
                    .unwrap()
                    .activity
                    .waiting
                    .len()
            }),
            count
        );
        click_drawer_control(&view, win, "filter");
        win.simulate_input("Review chapter");
        let prefix = if owner == "one" { "work/Books" } else { "other/Books" };
        let prefix = format!("Review chapter, project {prefix}, ");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes.iter().any(|(_, node)| {
                node.role() == Role::ListItem && node.label().is_some_and(|label| label.starts_with(&prefix))
            }),
            "{prefix}"
        );
        click_drawer_control(&view, win, "waiting");
        assert!(
            has(win, Role::Button, &format!("Continue child?, {source} · Turn 1")),
            "{source}"
        );
    }
}

#[gpui::test]
fn a_draft_in_a_question_keeps_its_waiting_row_on_one_line(cx: &mut TestAppContext) {
    bind(cx);
    let heights = [
        "Dear gardeners, Bring seeds. The volunteers",
        "Dear gardeners,\n\nBring seeds.\n\nThe volunteers",
    ]
    .map(|title| {
        let model = new_thread_before_inventory(cx);
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(true, true);
        threads["threads"][2]["pending"][0]["title"] = json!(title);
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-shift-l");
        assert!(has(
            win,
            Role::Button,
            &format!("{title}, other/Books · Second project · Turn 1")
        ));
        control_bounds(&view, win, "waiting:second:1:request:same")
            .unwrap()
            .size
            .height
    });
    assert_eq!(heights[0], heights[1]);
}

#[gpui::test]
fn chooser_tips_only_expand_a_title_that_did_not_fit(cx: &mut TestAppContext) {
    bind(cx);
    for (tip, clipped) in [
        ("Tip: Continue?, other/Books · Second project · Turn 1", false),
        (
            "Tip: Check the descriptions of all the photographs in the final chapter?, other/Books · Second project · Turn 1",
            true,
        ),
    ] {
        let label = tip.strip_prefix("Tip: ").unwrap();
        let (title, _) = label.split_once(", ").unwrap();
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(520.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut threads = waiting_threads(true, true);
        threads["threads"][2]["pending"][0]["title"] = json!(title);
        deliver(&view, win, threads);
        win.simulate_keystrokes("ctrl-shift-l");
        assert!(has(win, Role::Button, label));
        let target = "waiting:second:1:request:same";
        let row = control_bounds(&view, win, target).unwrap();
        for (y, shown) in [(row.top() + px(16.), clipped), (row.bottom() - px(16.), false)] {
            win.simulate_mouse_move(gpui::point(row.left() + px(26.), y), None, Default::default());
            show_tip(win);
            assert_eq!(win.debug_bounds(tip).is_some(), shown, "{title} at {y:?}");
            assert_eq!(control_bounds(&view, win, target), Some(row));
        }
        click_drawer_control(&view, win, target);
        deliver(&view, win, request_source("second"));
        assert_eq!(
            model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
            "second"
        );
    }
}

#[gpui::test]
fn the_activity_chooser_scales_its_heading_and_both_lines_of_each_choice(cx: &mut TestAppContext) {
    bind(cx);
    let mut previous = None;
    for scale in [11, 13, 20] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = super::text_size(scale);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(640.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        deliver(&view, win, waiting_threads(true, true));
        win.simulate_keystrokes("ctrl-shift-l");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let heading = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Status && n.label() == Some("Waiting for you · 2"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let option = control_bounds(&view, win, "waiting:second:1:request:same").unwrap();
        let height = heading.y1 - heading.y0;
        if let Some((last, row)) = previous {
            assert!(
                height > last && option.size.height >= row + px(2.),
                "{scale:?}: {height:?} {:?} after {last:?} {row:?}",
                option.size.height
            );
        }
        assert!(option.bottom() <= px(640.));
        previous = Some((height, option.size.height));
        win.simulate_keystrokes("end enter");
        deliver(&view, win, request_source("second"));
        assert_eq!(
            model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
            "second"
        );
    }
}

#[gpui::test]
fn activity_choices_use_the_same_numbers_as_the_full_project_even_outside_the_filter(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut threads = json!({"event":"threads","threads":[
        {"thread":"third","project":"one","title":"Review","started":300,"working":true,"queued":true},
        {"thread":"first","project":"one","title":"Review","started":100},
        {"thread":"second","project":"one","title":"Review","started":200,"working":true,"queued":true},
        {"thread":"single","project":"two","title":"Review","started":400,"working":true,"queued":true}
    ]});
    deliver(&view, win, threads.clone());
    win.simulate_keystrokes("ctrl-l right");
    assert!(has(win, Role::Label, "#3"));
    click_drawer_control(&view, win, "filter");
    win.simulate_input("other/Books");
    for kind in ["working", "queued"] {
        click_drawer_control(&view, win, kind);
        for (id, number) in [("third", 3), ("second", 2)] {
            assert!(
                has(win, Role::Button, &format!("Review #{number}, work/Books · {id}")),
                "{kind}: {id}"
            );
        }
        assert!(has(win, Role::Button, "Review, other/Books"));
        win.simulate_keystrokes("escape");
    }
    for (index, id) in [(0, "third"), (2, "second")] {
        threads["threads"][index]["waiting"] = json!(true);
        threads["threads"][index]["pending"] =
            json!([{"link":{"thread":id,"turn":1,"request":"same"},"title":"Continue?"}]);
    }
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-shift-l");
    for (id, number) in [("third", 3), ("second", 2)] {
        assert!(has(
            win,
            Role::Button,
            &format!("Continue?, work/Books · Review #{number} · {id} · Turn 1")
        ));
    }
    win.simulate_keystrokes("down enter");
    deliver(&view, win, request_source("second"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "second"
    );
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
    let mut threads = [("t-first", "Shared"), ("t-second", "Shared"), ("t-third", "Notes")].map(|(id, name)| {
        json!({"thread":id,"title":"Read chapter","project":"one","harness_name":name,"waiting":true,"working":true,
            "pending":[{"link":{"thread":id,"turn":1,"request":"same"},"title":"Continue?"}]})
    });
    threads[2]["pending"].as_array_mut().unwrap().push(json!({
        "link":{"thread":"t-third","turn":1,"request":"different"},"title":"Continue?"
    }));
    deliver(&view, win, json!({"event":"threads","threads":threads}));
    win.simulate_keystrokes("ctrl-shift-l");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button
                && node.label().is_some_and(|label| {
                    label.contains("Continue?")
                        && label.contains("Read chapter")
                        && label.contains("Notes")
                        && !label.contains("t-third")
                }))
            .count(),
        2
    );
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
fn a_held_click_on_an_activity_count_cannot_visit_a_replacement(cx: &mut TestAppContext) {
    bind(cx);
    for (key, replacement) in [
        ("working", "second"),
        ("working", "first"),
        ("queued", "second"),
        ("waiting", "first"),
        ("project-waiting:one", "first"),
        ("unread", "first"),
        ("failed", "first"),
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(820.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let listing = |id: &str, turn: u64| {
            let mut t = json!({"thread":id,"title":"Chapter","turns":turn,"project":"one"});
            match key {
                "waiting" | "project-waiting:one" => {
                    t["waiting"] = json!(true);
                    t["pending"] = json!([{"link":{"thread":id,"turn":turn,"request":"command"},"title":"Continue?"}]);
                }
                "unread" | "failed" => {
                    t["state"] = json!(if key == "unread" { "done" } else { "failed" });
                    t["unread"] = json!(true);
                }
                _ => t[key] = json!(true),
            }
            json!({"event":"threads","threads":[t]})
        };
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"first","title":"Chapter","turns":1,"project":"one","working":true}
            ]}),
        );
        win.simulate_keystrokes("ctrl-l");
        deliver(&view, win, listing("first", 1));
        let point = control_bounds(&view, win, key)
            .unwrap_or_else(|| panic!("{key}"))
            .center();
        win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        deliver(&view, win, listing(replacement, 2));
        assert!(control_bounds(&view, win, key).unwrap().contains(&point));
        win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(
            model.read_with(win, |m, _| m.agent.state().list_view() && !m.agent.opening_request()),
            "{key}"
        );
        click_drawer_control(&view, win, key);
        if key.contains("waiting") {
            assert!(model.read_with(win, |m, _| m.agent.opening_request()), "{key}");
        } else {
            assert!(
                model.read_with(win, |m, _| m.agent.state().thread() == Some(replacement)),
                "{key}"
            );
        }
    }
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
            crate::drawer::rows::Activity::all(m.agent.state().threads(), m.agent.stopping_threads()).waiting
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
        "project-disclosure:one",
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
        assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus, "{action}");
        model.read_with(win, |m, _| {
            assert!(m.agent.pending_question().is_none(), "{action}");
            if action == "project-heading:one" {
                assert!(!m.agent.state().list_view());
                assert_eq!(m.agent.state().draft_project().unwrap().id, "one");
                assert!(m.agent.current_draft().is_empty());
                let snapshot = m.agent.render_snapshot();
                assert!(snapshot.conversation_draft);
                assert!(snapshot.unsent_threads.iter().any(|d| d.text == "Keep this draft"));
            } else {
                assert!(m.agent.state().list_view(), "{action}");
                assert_eq!(m.agent.current_draft(), "Keep this draft", "{action}");
            }
        });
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
fn visiting_a_permission_focuses_its_disclosure_and_leaves_the_draft_alone(cx: &mut TestAppContext) {
    bind(cx);
    for (width, keyboard) in [(360., false), (760., true)] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        deliver(&view, win, projects());
        deliver(&view, win, waiting_threads(true, true));
        if keyboard {
            win.simulate_keystrokes("ctrl-shift-l down enter");
        } else {
            win.simulate_keystrokes("ctrl-l");
            click_drawer_control(&view, win, "project-waiting:two");
        }
        let mut source = request_source("second");
        source["source"]["turns"][0]["requests"] = json!([{
            "request":"same","kind":"command","state":"waiting","detail":"printf HARBOR",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
        }]);
        deliver(&view, win, source);
        assert!(has(win, Role::Label, "printf HARBOR"));
        for (key, collapsed) in [("", false), ("enter", true), ("space", false)] {
            if !key.is_empty() {
                super::press_and_hold(win, key);
            }
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            let toggle = if collapsed { "Expand" } else { "Collapse" };
            assert_eq!(focus.label(), Some(format!("{toggle} Allow this command?").as_str()));
            model.read_with(win, |m, _| {
                assert_eq!(m.agent.pending_ask().unwrap().collapsed, collapsed);
                assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
            });
        }
        win.update(gpui::Window::simulate_next_frame);
        win.simulate_keystrokes("alt-2");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().turns()[0].requests[0].sending.as_deref(), Some("no"));
        });
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        win.simulate_input(" here");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep this draft here"
        );
    }
}

#[gpui::test]
fn withdrawing_a_share_returns_the_keyboard_and_an_arrival_does_not_interrupt_typing(cx: &mut TestAppContext) {
    bind(cx);
    for (tab, replacement) in [(false, false), (true, false), (true, true)] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(960.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let mut rows = waiting_threads(false, true);
        rows["threads"][2]["pending"][0]["link"]["share"] = json!(true);
        deliver(&view, win, rows);
        win.simulate_keystrokes("ctrl-shift-l");
        let mut source = request_source("second");
        source["link"]["share"] = json!(true);
        source["source"]["turns"][0]["requests"] = json!([]);
        source["source"]["turns"][0]["share_requests"] =
            json!([{"request":"same","kind":"clipboard","state":"waiting"}]);
        deliver(&view, win, source.clone());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
        assert!(
            focus.label().is_some_and(|name| name.starts_with("Collapse Share")),
            "{:?}",
            focus.label()
        );
        if tab {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            assert_eq!(focus.label(), Some("Share once"));
        }
        let mut working = source["source"].take();
        working["reply"] = json!("resumed");
        working["turns"][0]["share_requests"] = json!([]);
        let command = json!([{
            "request":"same","kind":"command","state":"waiting","detail":"printf HARBOR",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]
        }]);
        if replacement {
            working["turns"][0]["requests"] = command.clone();
            deliver(&view, win, working.clone());
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focus = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
            assert_eq!(focus.label(), Some("Collapse Allow this command?"));
            win.simulate_keystrokes("enter");
            assert!(model.read_with(win, |m, _| m.agent.state().turns()[0].requests[0].sending.is_none()));
            working["turns"][0]["requests"] = json!([]);
        }
        deliver(&view, win, working.clone());
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.pending_ask().is_none()));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_input("While you work");
        working["turns"][0]["requests"] = command;
        working["turns"][0]["requests"][0]["request"] = json!("new");
        deliver(&view, win, working);
        assert!(has(win, Role::Label, "printf HARBOR"));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_input(" 1");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "While you work 1");
            assert!(m.agent.state().turns()[0].requests[0].sending.is_none());
        });
    }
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
    assert!(has(win, Role::Status, "Waiting for you · 2"));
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
    assert!(has(win, Role::Status, "Waiting for you · 1"));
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
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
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
        let model = super::child_drawer(cx);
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
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, back) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Back to where you left off"))
            .expect("Back returns to the reading position, not necessarily the list");
        assert_eq!(back.keyboard_shortcut(), Some("Alt+ArrowLeft"));
        let point = control_bounds(&view, win, "request-back").unwrap().center();
        win.simulate_mouse_move(point, None, Default::default());
        show_tip(win);
        assert!(win.debug_bounds("Tip: Back to where you left off (Alt+Left)").is_some());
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

pub(super) fn focus_outline(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) -> gpui::Quad {
    let center = control_bounds(view, win, id).unwrap().center();
    win.update(|w, _| {
        let point = center.scale(w.scale_factor());
        w.painted_quads()
            .into_iter()
            .find(|q| {
                q.border_style == gpui::BorderStyle::Dashed
                    && q.border_widths.left.0 > 0.
                    && q.border_color.a > 0.
                    && q.bounds.contains(&point)
            })
            .unwrap_or_else(|| panic!("no focus outline on {id}"))
    })
}

#[gpui::test]
fn focus_uses_the_same_stroke_on_rows_and_their_buttons(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_dark(), nullkeel_light()] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.themes = Some(crate::theme_catalog::showing(&theme)));
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(640.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{"thread":"notes","title":"Footnotes","working":true}]}),
        );
        win.simulate_keystrokes("ctrl-l");
        let mut stroke = None;
        for target in [
            "project-heading:none",
            "thread:notes",
            "stop-thread:notes",
            "thread-details:notes",
        ] {
            let quad = focus_outline(&view, win, target);
            let outline = (quad.border_widths, quad.border_color);
            assert_eq!(*stroke.get_or_insert(outline), outline, "{target}");
            win.simulate_keystrokes("down");
        }
    }
}

#[gpui::test]
fn long_names_keep_folding_start_stop_and_details_in_reach_in_each_layout_and_theme(cx: &mut TestAppContext) {
    bind(cx);
    let name = "The manuscript from the other side of the river, with a long title";
    let title = "Check the chapter about the bridge and the footpath through the old town";
    for theme in [nullkeel_light(), nullkeel_dark()] {
        for (width, popped) in [(360., false), (760., false), (1024., true)] {
            let model = new_thread_before_inventory(cx);
            model.update(cx, |m, _| {
                let mut catalog = crate::theme_catalog::showing(&theme);
                catalog.active.text_size = super::text_size(20);
                m.themes = Some(catalog);
                m.drawer_columns.threads = std::num::NonZeroU16::new(224);
            });
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, popped, cx));
            win.simulate_resize(size(px(width), px(super::text_size(20).grow(760.))));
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
                        "parent":{"access":"files-only","thread":"notes","turn":1,"group":"check","task":"review"}},
                    {"thread":"home","title":"Unrelated","cwd":"/work/Books"}
                ]}),
            );
            let composer = win.debug_bounds("composer-surround");
            win.simulate_keystrokes("ctrl-l");
            assert!(has(win, Role::Button, &format!("New thread in {name}")));
            assert!(has(win, Role::Button, "No project"));
            assert!(control_bounds(&view, win, "thread:notes").is_none());
            assert!(control_bounds(&view, win, "thread:home").is_some());
            let heading = control_bounds(&view, win, "project-heading:one").unwrap();
            let plus = control_bounds(&view, win, "new-thread-in:one").unwrap();
            if style::layout_for(width) == style::Layout::Single {
                let filter = win.debug_bounds("thread-filter").unwrap();
                let composer = composer.unwrap();
                assert_eq!(filter.left(), composer.left());
                assert_eq!(filter.right(), composer.right());
            }
            assert!(
                heading.right() <= plus.left() && heading.size.width > px(54.),
                "{heading:?} {plus:?}"
            );
            win.simulate_keystrokes("right");
            let row = control_bounds(&view, win, "thread:notes").unwrap();
            let stop = control_bounds(&view, win, "stop-thread:notes").unwrap();
            let details = control_bounds(&view, win, "thread-details:notes").unwrap();
            let path = control_bounds(&view, win, "project-details:one").unwrap();
            let one_line = model.read_with(win, |m, _| m.palette().grow(32.));
            assert!(row.size.height <= one_line && row.size.width > px(124.), "{row:?}");
            assert!(
                row.right() <= stop.left() && stop.right() <= details.left(),
                "{row:?} {stop:?} {details:?}"
            );
            view.read_with(win, |v, _| {
                assert!(details.right() <= v.list_scroll().bounds().right(), "{details:?}");
            });
            assert!(has(win, Role::Button, &format!("Stop {title}")));
            win.simulate_keystrokes("down down down right");
            let opened = control_bounds(&view, win, "thread:notes").unwrap();
            assert_eq!(control_bounds(&view, win, "stop-thread:notes"), Some(stop));
            assert_eq!(control_bounds(&view, win, "thread-details:notes"), Some(details));
            let harness = win.debug_bounds("detail-value-Harness").unwrap();
            let model_name = win.debug_bounds("detail-value-Model").unwrap();
            assert_eq!(harness.left(), model_name.left());
            let id = win.debug_bounds("detail-value-Model ID").unwrap();
            let palette = model.read_with(win, |m, _| m.palette());
            let line = palette.interface.line(18.);
            assert!(harness.size.height >= line && harness.size.height % line == px(0.));
            assert!(id.size.height >= palette.mono.px(18.));
            assert_eq!(id.size.height % palette.mono.px(18.), px(0.));
            let mark = win.debug_bounds("detail-harness-icon").unwrap();
            assert!(mark.right() + px(4.) <= harness.left(), "{width} {mark:?} {harness:?}");
            assert!(mark.left() >= win.debug_bounds("detail-label-Harness").unwrap().right());
            let name = win.debug_bounds("thread-title-notes").unwrap();
            for key in [
                "detail-label-Harness",
                "detail-label-Model",
                "detail-label-Model ID",
                "detail-label-Effort",
            ] {
                let label = win.debug_bounds(key).unwrap();
                assert_eq!(label.left(), name.left(), "{width} {key}");
                let minimum = if style::layout_for(width) == style::Layout::Single {
                    12.
                } else {
                    8.
                };
                assert!(harness.left() >= label.right() + px(minimum), "{width} {key}");
            }
            assert!(details.left() - stop.right() >= px(8.), "{stop:?} {details:?}");
            assert!(row.top() - path.bottom() >= px(4.), "{path:?} {row:?}");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            let inset = f64::from(f32::from(row.left())) + 36.;
            let limit = f64::from(f32::from(details.right()));
            let header_bottom = f64::from(f32::from(opened.bottom())) * scale;
            let mut title_bottom = None;
            let mut field_left = None;
            let mut previous_bottom = header_bottom;
            for expected in [
                title,
                "Working",
                "Queued",
                "OpenCode",
                "Model writer",
                "books/writer",
                "Effort high",
                "/work/Notes",
            ] {
                let mut labels = tree
                    .nodes
                    .iter()
                    .filter(|(_, node)| node.role() == Role::Label && node.label() == Some(expected));
                let bounds = labels
                    .next()
                    .unwrap_or_else(|| panic!("{expected} at {width}"))
                    .1
                    .bounds()
                    .unwrap();
                assert!(labels.next().is_none(), "{expected} appears twice");
                assert!(
                    bounds.x0 >= inset * scale && bounds.x1 <= limit * scale,
                    "{expected} at {width}: {bounds:?} outside the thread column"
                );
                if expected == title || matches!(expected, "Working" | "Queued") {
                    assert!(
                        bounds.y1 <= header_bottom && bounds.x1 <= f64::from(f32::from(stop.left())) * scale,
                        "{expected} at {width}: {bounds:?} outside {opened:?}"
                    );
                    if expected == title {
                        assert!(
                            bounds.x1 >= (f64::from(f32::from(stop.left())) - 8.) * scale,
                            "the title at {width} has only {bounds:?} in {opened:?}"
                        );
                        title_bottom = Some(bounds.y1);
                    } else {
                        assert!(bounds.y0 >= title_bottom.unwrap());
                    }
                } else {
                    assert!(bounds.y0 >= previous_bottom, "{expected} at {width}: {bounds:?}");
                    assert!(bounds.x0 >= (inset + 48.) * scale);
                    assert_eq!(*field_left.get_or_insert(bounds.x0), bounds.x0);
                    previous_bottom = bounds.y1;
                }
            }
            click_drawer_control(&view, win, "thread-details:notes");
            assert!(!has(win, Role::Label, "Effort high"));
            click_drawer_control(&view, win, "thread-details:notes");
            assert!(has(win, Role::Label, "Effort high"));
            click_drawer_control(&view, win, "stop-thread:notes");
            assert!(model.read_with(win, |m, _| m.agent.state().thread().is_none()));
            click_drawer_control(&view, win, "project-disclosure:one");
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
fn a_long_draft_destination_leaves_its_folder_activity_in_view(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[
            {"id":"one","name":"A complete guide to the islands of the Pacific Northwest","primary":"/work/Books"}
        ]}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"notes","title":"Check the notes","cwd":"/work/Books","working":true},
            {"thread":"draft","title":"Another folder","cwd":"/work/B","working":true}
        ]}),
    );
    assert!(control_bounds(&view, win, "add-project").unwrap().size.width > px(80.));
    win.simulate_keystrokes("ctrl-l");
    assert!(control_bounds(&view, win, "add-project").unwrap().size.width > px(80.));
    click_drawer_control(&view, win, "new-thread-in:one");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let status = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Status && node.label() == Some("1 working"))
        .expect("activity has its own space beside a long destination")
        .1
        .bounds()
        .unwrap();
    let add = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Add project"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        status.width() > 44. && status.x1 <= add.x0 && status.y0 >= add.y0 && status.y1 <= add.y1,
        "{status:?} {add:?}"
    );
    let target = control_bounds(&view, win, "add-project").unwrap();
    let destination = control_bounds(&view, win, "draft-destination").unwrap();
    let name = win.debug_bounds("thread-project-name").unwrap();
    assert!(name.size.width >= px(120.), "{name:?} {target:?}");
    assert!((px(28.)..=px(40.)).contains(&target.size.width), "{target:?}");
    assert!(
        destination.size.height <= target.size.height,
        "{destination:?} {target:?}"
    );
    win.simulate_mouse_move(target.center(), None, Default::default());
    show_tip(win);
    assert!(win.debug_bounds("Tip: Add project (Ctrl+P)").is_some());
    win.simulate_mouse_move(destination.center(), None, Default::default());
    show_tip(win);
    let tip =
        "Tip: A complete guide to the islands of the Pacific Northwest\n/work/Books\nChange destination (Ctrl+Shift+P)";
    assert!(win.debug_bounds(tip).is_some());
    deliver(&view, win, json!({"event":"threads","threads":[]}));
    assert_eq!(control_bounds(&view, win, "add-project").unwrap(), target);
    assert!(!has(win, Role::Status, "1 working"));
    assert!(!has(win, Role::Status, "0 working"));
}

#[gpui::test]
fn a_draft_shows_waiting_work_in_its_folder_and_returns_from_the_right_request(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut threads = waiting_threads(true, true);
    threads["threads"][1]["cwd"] = json!("/work/Books/notes");
    threads["threads"][2]["cwd"] = json!("/work/Books");
    threads["threads"][3]["queued"] = json!(true);
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "new-thread-in:one");
    win.simulate_input("Keep the ending");
    assert!(has(win, Role::Status, "1 waiting"));
    assert!(!has(win, Role::Status, "2 working"));
    assert!(has(win, Role::Button, "Open 1 waiting request in /work/Books"));
    let count = control_bounds(&view, win, "folder-activity").unwrap();
    let project = control_bounds(&view, win, "draft-destination").unwrap();
    let add = control_bounds(&view, win, "add-project").unwrap();
    assert!(project.right() <= count.left() && count.right() <= add.left());
    win.simulate_mouse_move(count.center(), None, Default::default());
    show_tip(win);
    assert!(
        win.debug_bounds("Tip: Open 1 waiting request in /work/Books\n1 working · 1 queued")
            .is_some()
    );
    click_drawer_control(&view, win, "folder-activity");
    deliver(&view, win, request_source("second"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.pending_question().unwrap().thread),
        "second"
    );
    win.simulate_keystrokes("alt-left");
    win.simulate_input(" here");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep the ending here"
    );
}

#[gpui::test]
fn a_draft_only_counts_live_work_in_its_exact_destination(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(600.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "new-thread-in:one");
    let add = control_bounds(&view, win, "add-project").unwrap();
    for flags in 0..8 {
        let (waiting, working, queued) = (flags & 4 != 0, flags & 2 != 0, flags & 1 != 0);
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"old","archived":true,"cwd":"/work/Books","working":true,"waiting":true,"queued":true},
                {"thread":"sibling","cwd":"/work/Bookshelf","waiting":true,"working":true,"queued":true},
                {"thread":"here","cwd":"/work/Books","waiting":waiting,"working":working,"queued":queued}
            ]}),
        );
        let current = if waiting {
            "waiting"
        } else if working {
            "working"
        } else {
            "queued"
        };
        for kind in ["waiting", "working", "queued"] {
            assert_eq!(
                has(win, Role::Status, &format!("1 {kind}")),
                flags != 0 && current == kind,
                "{flags} {kind}"
            );
        }
        assert_eq!(control_bounds(&view, win, "add-project").unwrap(), add);
        assert_eq!(control_bounds(&view, win, "folder-activity").is_some(), flags != 0);
    }
    deliver_event(&view, win, AgentEvent::Disconnected);
    assert!(control_bounds(&view, win, "folder-activity").is_none());
    assert!(!has(win, Role::Status, "1 waiting"));
}

#[gpui::test]
fn the_folder_shortcut_does_not_redirect_enter_when_work_finishes(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut threads = waiting_threads(true, true);
    for i in [1, 2] {
        threads["threads"][i]["cwd"] = json!("/work/Books");
    }
    deliver(&view, win, threads);
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "new-thread-in:one");
    win.simulate_input("Next revision");
    let focused = |win: &mut VisualTestContext, label: &str| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .any(|(id, n)| *id == tree.focus && n.label() == Some(label))
    };
    let waiting = "Open 2 waiting requests in /work/Books";
    for _ in 0..24 {
        if focused(win, waiting) {
            break;
        }
        win.simulate_keystrokes("tab");
    }
    assert!(focused(win, waiting));
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Dialog, "Waiting for you"));
    deliver(&view, win, waiting_threads(false, false));
    win.simulate_keystrokes("escape");
    assert!(focused(win, "No requests waiting in /work/Books"));
    win.simulate_keystrokes("enter");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Next revision"
    );
    assert!(model.read_with(win, |m, _| m.agent.state().thread().is_none()));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    assert!(has(win, Role::Button, "Open 1 working thread in /work/Books"));
    win.simulate_keystrokes("shift-tab enter");
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("other")
    );
}

#[gpui::test]
fn keyboard_navigation_keeps_every_project_control_clear_of_the_scroll_fade(cx: &mut TestAppContext) {
    bind(cx);
    for width in [360., 428., 920.] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(420.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let projects: Vec<_> = (0..16)
            .map(|i| json!({"id":format!("p-{i}"), "name":format!("Book {i}"), "primary":format!("/work/Book-{i}")}))
            .collect();
        deliver(&view, win, json!({"event":"projects","projects":projects}));
        deliver(&view, win, json!({"event":"threads","threads":[]}));
        win.simulate_keystrokes("ctrl-l end");
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.list_scroll().offset().y < px(0.)));
        win.simulate_keystrokes("ctrl-n ctrl-l");
        win.run_until_parked();
        assert_eq!(view.read_with(win, |v, _| v.list_scroll().offset().y), px(0.));
        assert_eq!(win.debug_bounds("drawer-top-fade"), None, "{width}");
        let visible = |win: &mut VisualTestContext, id: &str| {
            win.run_until_parked();
            let outline = focus_outline(&view, win, id).bounds;
            let area = view.read_with(win, |v, _| v.list_scroll().bounds());
            let top = win
                .debug_bounds("drawer-top-fade")
                .map_or(area.top(), |fade| fade.bottom());
            let scale = win.update(|w, _| w.scale_factor());
            assert!(
                outline.top() >= top.scale(scale) && outline.bottom() <= area.bottom().scale(scale),
                "{width} {id} {outline:?} {top:?}"
            );
        };
        let rows: Vec<_> = (0..16)
            .flat_map(|i| {
                [
                    "project-heading",
                    "project-disclosure",
                    "new-thread-in",
                    "project-options",
                ]
                .map(|action| format!("{action}:p-{i}"))
            })
            .collect();
        visible(win, &rows[0]);
        for id in rows.iter().skip(1) {
            win.simulate_keystrokes("tab");
            visible(win, id);
        }
        for id in rows.iter().rev().skip(1) {
            win.simulate_keystrokes("shift-tab");
            visible(win, id);
        }
        win.simulate_keystrokes("end");
        for (i, id) in rows
            .iter()
            .rev()
            .filter(|id| !id.starts_with("project-options:") && !id.starts_with("project-disclosure:"))
            .enumerate()
        {
            if i > 0 {
                win.simulate_keystrokes("up");
            }
            visible(win, id);
        }
        win.simulate_keystrokes("end home");
        win.run_until_parked();
        assert_eq!(view.read_with(win, |v, _| v.list_scroll().offset().y), px(0.));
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
    win.simulate_keystrokes("left menu down down down down down down down down down enter");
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
    deliver_event(&view, win, AgentEvent::DefaultMode("ask-first".into()));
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
    assert_send(win, true, "Send message · Enter");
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
    assert_send(win, false, "Check the choices for this folder");
    click_drawer_control(&view, win, "picker");
    assert!(has(win, Role::Label, "This project · Model"));
    assert!(has(win, Role::Label, "Lever Settings · Harness, Mode"));
    click_drawer_control(&view, win, "picker-model:acme/small");
    if !view.read_with(win, |v, _| v.picker_open) {
        click_drawer_control(&view, win, "picker");
    }
    assert!(has(win, Role::Label, "This draft · Model"));
    assert!(model.read_with(win, |m, _| m.agent.state().draft_problem().is_none()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert_send(win, true, "Send message · Enter");
}

pub(super) fn assert_send(win: &mut VisualTestContext, enabled: bool, description: &str) {
    assert_send_action(win, "Send message", enabled, description);
}

fn assert_send_action(win: &mut VisualTestContext, label: &str, enabled: bool, description: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, send) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
        .unwrap_or_else(|| panic!("Missing {label}"));
    assert_eq!(send.is_disabled(), !enabled, "{description}");
    assert_eq!(send.keyboard_shortcut(), enabled.then_some("Enter"));
    assert_eq!(send.description(), Some(description));
}

#[gpui::test]
fn a_changed_destination_blocks_send_before_enter_until_the_person_chooses_again(cx: &mut TestAppContext) {
    bind(cx);
    let warning = "The project folder changed. Choose a destination with Ctrl+Shift+P.";
    for change in ["removed", "moved", "replaced"] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(640.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let mut list = projects();
        list["projects"][1]["folder_identities"] = json!({"/other/Books":"original"});
        deliver(&view, win, list.clone());
        win.simulate_keystrokes("ctrl-l down down ctrl-shift-n");
        win.simulate_input("Keep this draft");
        let models = json!({"reply":"models","instance":"opencode","supported":true,
            "models":[{"id":"acme/small","name":"Small"}],"default":"acme/small"});
        deliver(&view, win, models.clone());
        list["projects"][1]["name"] = json!("Stories");
        deliver(&view, win, list.clone());
        assert_send(win, true, "Send message · Enter");
        assert!(!has(win, Role::Alert, warning));
        assert!(!has(win, Role::Button, "Choose destination"));
        let (target, folder) = match change {
            "removed" => {
                list["projects"].as_array_mut().unwrap().pop();
                ("one", "/work/Books")
            }
            "moved" => {
                list["projects"][1]["primary"] = json!("/other/Stories");
                ("two", "/other/Stories")
            }
            _ => {
                list["projects"][1]["folder_identities"] = json!({"/other/Books":"different"});
                ("two", "/other/Books")
            }
        };
        deliver(&view, win, list);
        assert_send(win, false, warning);
        assert!(has(win, Role::Alert, warning));
        assert!(has(win, Role::Button, "Choose destination"));
        assert!(!has(win, Role::Button, "Recover folder"));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_keystrokes("enter");
        model.read_with(win, |m, _| {
            assert!(!m.agent.state().sending());
            assert!(!m.agent.render_snapshot().checking_start);
            assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
            assert_eq!(m.agent.current_draft(), "Keep this draft");
        });
        click_drawer_control(&view, win, "choose-draft-destination");
        assert!(control_bounds(&view, win, &format!("destination:{target}")).is_some());
        assert!(!has(win, Role::Alert, warning));
        let expected = (change != "removed").then(|| target.to_owned());
        view.read_with(win, |v, _| {
            assert_eq!(
                v.project_row.action.as_deref(),
                Some(&crate::agent::ThreadAction::SetDestination(expected)),
                "{change}"
            );
        });
        win.simulate_keystrokes("escape");
        assert!(has(win, Role::Alert, warning));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        if change == "replaced" {
            assert_eq!(super::focus_button(win, "Choose destination"), 1);
            win.simulate_keystrokes("enter");
        } else {
            win.simulate_keystrokes("ctrl-shift-p");
        }
        if change == "removed" {
            click_drawer_control(&view, win, &format!("destination:{target}"));
        } else {
            win.simulate_keystrokes("enter");
        }
        deliver(&view, win, models);
        assert!(!has(win, Role::Alert, warning));
        assert!(!has(win, Role::Button, "Choose destination"));
        assert_send(win, true, "Send message · Enter");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.state().cwd(), Some(folder));
            assert_eq!(m.agent.current_draft(), "Keep this draft");
        });
    }
}

fn deliver_catalog(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reply: AgentEvent) {
    let scope = view.read_with(win, |v, cx| v.model.read(cx).agent.state().catalog_scope());
    deliver_event(
        view,
        win,
        AgentEvent::Catalog {
            scope,
            instance: Some("opencode".into()),
            reply: Box::new(reply),
        },
    );
}

fn catalog_error(code: &str, message: &str) -> AgentEvent {
    AgentEvent::Error {
        code: code.into(),
        message: message.into(),
        request: None,
    }
}

#[test]
fn recover_folder_stands_out_on_the_warning_in_every_theme() {
    for theme in crowbar_theme::builtin_themes() {
        let p = crate::theme::Palette::from_colors(&theme.colors);
        let colors = super::super::controls::recovery_colors(p);
        let ground = style::block_fill(p);
        assert_eq!(colors.bg, None, "{}", theme.id);
        for fill in [colors.hover_bg.unwrap(), colors.focus_bg.unwrap()] {
            assert_ne!(fill, ground, "{}", theme.id);
            assert!(crowbar_theme::contrast_ratio(colors.text, fill) >= 4.5, "{}", theme.id);
            assert!(
                crowbar_theme::contrast_ratio(colors.focus_border, fill) >= 3.,
                "{}",
                theme.id
            );
        }
        assert!(
            crowbar_theme::contrast_ratio(colors.text, ground) >= 4.5,
            "{}",
            theme.id
        );
    }
}

#[gpui::test]
fn a_draft_can_recover_its_saved_folder_from_the_warning_without_sending(cx: &mut TestAppContext) {
    bind(cx);
    cx.update(crowbar_ui::load_fonts);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(560.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut list = projects();
    list["projects"][1]["folder_identities"] = json!({"/other/Books":"original"});
    deliver(&view, win, list.clone());
    win.simulate_keystrokes("ctrl-l down down ctrl-shift-n");
    win.simulate_input("Keep this draft");
    win.simulate_keystrokes("enter");
    let message = "The project folder was replaced or redirected. Choose Recover folder to review it.";
    for code in ["harness-error", "project-error"] {
        deliver_catalog(&view, win, catalog_error(code, message));
        assert!(has(win, Role::Alert, message));
        assert_eq!(has(win, Role::Button, "Recover folder"), code == "project-error");
    }
    for scale in [11, 13, 20] {
        model.update(win, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = super::text_size(scale);
            m.themes = Some(catalog);
        });
        for (width, height) in [(320., 320.), (360., 480.), (320., 560.), (360., 640.), (580., 560.)] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let action = control_bounds(&view, win, "recover-draft-folder").unwrap();
            let area = win.debug_bounds("composer-surround").unwrap();
            assert!(
                action.left() > px(0.)
                    && action.right() < px(width)
                    && action.top() > px(0.)
                    && action.bottom() <= area.top()
                    && area.bottom() <= px(height),
                "{width} × {height} {scale:?}: {action:?}, {area:?}"
            );
        }
    }
    win.simulate_input(" as written");
    assert!(has(win, Role::Button, "Recover folder"));
    for pointer in [false, true] {
        if pointer {
            click_drawer_control(&view, win, "recover-draft-folder");
        } else {
            assert_eq!(super::focus_button(win, "Recover folder"), 1);
            win.simulate_keystrokes("shift-tab tab enter");
        }
        assert!(has(win, Role::Dialog, "Recover project folder"));
        assert!(!has(win, Role::Alert, message));
        model.read_with(win, |m, _| {
            let ProjectPanel::Recover { request, .. } = &m.agent.project().panel else {
                panic!("missing folder review");
            };
            assert_eq!(request.project, "two");
            assert_eq!(request.path, "/other/Books");
            assert!(!m.agent.project().saving);
        });
        win.simulate_keystrokes("escape");
        assert!(has(win, Role::Alert, message));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| {
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
            assert_eq!(m.agent.current_draft(), "Keep this draft as written");
        });
    }
    list["projects"][1]["folder_identities"] = json!({"/other/Books":"different"});
    deliver(&view, win, list);
    assert!(!has(win, Role::Button, "Recover folder"));
    assert_send(
        win,
        false,
        "The project folder changed. Choose a destination with Ctrl+Shift+P.",
    );
}

#[gpui::test]
fn the_first_turn_keeps_its_destination_until_the_thread_summary_arrives(cx: &mut TestAppContext) {
    bind(cx);
    for project in [Some("one"), None] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
        win.simulate_resize(size(px(428.), px(840.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        win.simulate_keystrokes("ctrl-shift-p");
        click_drawer_control(&view, win, &format!("destination:{}", project.unwrap_or("none")));
        win.simulate_input("North sails at dawn. East sails at noon. Which ferry sails at noon?");
        deliver(
            &view,
            win,
            json!({"reply":"models","instance":"opencode","supported":true,
            "models":[{"id":"acme/small","name":"Small"}],"default":"acme/small"}),
        );
        win.simulate_keystrokes("enter");
        assert!(model.read_with(win, |m, _| m.agent.state().sending()));
        let before = win.debug_bounds("thread-project-name").unwrap();
        deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
        for update in [false, true] {
            if update {
                deliver(
                    &view,
                    win,
                    json!({"event":"thread-changes","removed":[],"threads":[{"thread":"another"}]}),
                );
            }
            assert!(!has(win, Role::Label, "/work/Books"));
            let name = win.debug_bounds("thread-project-name").unwrap();
            assert_eq!(name.origin.y, before.origin.y);
            if project.is_some() {
                assert!(has(win, Role::Button, "Project Books, /work/Books"));
            } else {
                assert!(has(win, Role::Label, "No project"));
            }
            assert!(!has(
                win,
                Role::Button,
                "Move conversation or start fresh from an excerpt"
            ));
            model.read_with(win, |m, _| {
                assert!(m.agent.state().draft_project().is_none());
                assert!(!m.agent.state().destination_chosen());
                assert!(m.agent.state().open_thread_summary().is_none());
            });
        }
        if project.is_some() {
            win.simulate_keystrokes("ctrl-shift-p");
            assert!(model.read_with(win, |m, _| m.agent.project().panel
                == ProjectPanel::Inspect("one".into())));
            win.simulate_keystrokes("escape");
        }
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"first","title":"Ferry times","cwd":"/other/Books","working":true,"project":"two"}
            ]}),
        );
        assert!(has(win, Role::Button, "Project Books, /other/Books"));
        assert!(!has(win, Role::Button, "Project Books, /work/Books"));
        deliver(
            &view,
            win,
            json!({"event":"thread-changes","removed":["first"],"threads":[]}),
        );
        assert!(!has(win, Role::Button, "Project Books, /work/Books"));
        assert!(!has(win, Role::Label, "No project"));
    }
}

#[gpui::test]
fn a_restored_project_shows_the_check_and_refuses_an_unavailable_pick(cx: &mut TestAppContext) {
    use crate::agent::slash::Run;

    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut list = projects();
    list["projects"][1]["folder_identities"] = json!({"/other/Books":"original"});
    deliver(&view, win, list);
    model.update(win, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Pick(Run::PickModel("zen/big-pickle".into())));
    });
    win.simulate_input("Keep the draft");
    win.simulate_keystrokes("ctrl-shift-p");
    click_drawer_control(&view, win, "destination:two");
    win.simulate_keystrokes("enter");
    deliver_catalog(&view, win, catalog_error("project-error", "The folder is missing."));
    click_drawer_control(&view, win, "recover-draft-folder");
    click_drawer_control(&view, win, "confirm-recovery");
    deliver_event(&view, win, AgentEvent::ProjectSaved(Some("two".into())));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    model.read_with(win, |m, _| {
        assert!(m.agent.state().error().is_none());
        assert!(!m.agent.state().sending());
        assert_eq!(m.agent.state().pending_model(), Some("zen/big-pickle"));
        assert_eq!(m.agent.current_draft(), "Keep the draft");
    });
    assert_send_action(win, "Check & send", true, "Check folder and send · Enter");
    win.simulate_keystrokes("enter");
    assert_send(win, false, "Checking choices for this folder…");
    deliver_catalog(
        &view,
        win,
        parse_agent_event(&json!({"reply":"models","instance":"opencode","supported":true,
                "models":[{"id":"acme/small","name":"Small"}],"default":"acme/small"}))
        .unwrap(),
    );
    assert_send(win, false, "Check the choices for this folder");
    model.read_with(win, |m, _| {
        assert!(
            m.agent
                .state()
                .error()
                .is_some_and(|message| message.contains("zen/big-pickle"))
        );
        assert!(!m.agent.state().sending());
        assert_eq!(m.agent.state().cwd(), Some("/other/Books"));
        assert_eq!(m.agent.current_draft(), "Keep the draft");
    });
}

#[gpui::test]
fn an_unavailable_project_folder_offers_a_recheck_and_keeps_the_draft(cx: &mut TestAppContext) {
    bind(cx);
    cx.update(crowbar_ui::load_fonts);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l down down ctrl-shift-n");
    win.simulate_input("Keep this draft");
    win.simulate_keystrokes("enter");
    assert_send(win, false, "Checking choices for this folder…");
    let message = "The project folder is missing. Check its location.";
    deliver_catalog(&view, win, catalog_error("project-error", message));
    assert_send_action(win, "Check & send", true, "Check folder and send · Enter");
    assert!(has(win, Role::Alert, message));
    assert!(!has(win, Role::Button, "Recover folder"));
    let button = control_bounds(&view, win, "send").unwrap();
    for y in [button.top() + px(2.), button.center().y, button.bottom() - px(2.)] {
        win.simulate_mouse_move(gpui::point(button.center().x, y), None, Default::default());
        show_tip(win);
        let hint = win.debug_bounds("Tip: Check folder and send · Enter").unwrap();
        assert!(hint.bottom() <= button.top(), "{hint:?} over {button:?}");
        win.simulate_mouse_move(gpui::point(px(5.), px(100.)), None, Default::default());
    }
    for scale in [11, 13, 20] {
        model.update(win, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = super::text_size(scale);
            m.themes = Some(catalog);
        });
        for width in [320., 340., 360., 427., 520., 580., 640., 670., 680., 900.] {
            win.simulate_resize(size(px(width), px(480.)));
            win.run_until_parked();
            let send = control_bounds(&view, win, "send").unwrap();
            let share = control_bounds(&view, win, "share-use").unwrap();
            let area = win.debug_bounds("composer-surround").unwrap();
            let label = win.debug_bounds("send-label:Check & send").unwrap();
            assert!(
                label.left() > send.left()
                    && label.right() < send.right()
                    && label.top() >= send.top()
                    && label.bottom() <= send.bottom()
                    && share.right() + px(6.) <= send.left()
                    && send.right() < area.right(),
                "{width} {scale:?}: {share:?}, {send:?}, {label:?} in {area:?}"
            );
        }
    }
    win.simulate_keystrokes("enter");
    assert_send(win, false, "Checking choices for this folder…");
    assert!(!has(win, Role::Button, "Check & send"));
    assert!(!has(win, Role::Alert, message));
    model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep this draft"));
}

#[gpui::test]
fn an_unconfirmed_delivery_can_be_checked_after_editing_or_clearing_the_message(cx: &mut TestAppContext) {
    use crate::agent::{AgentController, AgentEffect, ThreadAction};
    bind(cx);
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent = AgentController::restore(Default::default(), 1);
        let mut connected = connected_before_first_model();
        let AgentEvent::Connected { status, .. } = &mut connected else {
            unreachable!()
        };
        status.harnesses = vec!["OpenCode".into()];
        status.harness_ids = vec!["opencode".into()];
        status.models_chosen = true;
        status.default_mode = Some("full-access".into());
        status.new_thread.instance = Some("opencode".into());
        m.agent.handle_event(connected);
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::New));
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"models","instance":"opencode","supported":true,
        "models":[{"id":"acme/small","name":"Small"}],"default":"acme/small"}),
    );
    win.simulate_input("First message");
    let key = model.update(win, |m, _| {
        let effects = m.agent.handle_intent(AgentIntent::Enter);
        let key = effects
            .iter()
            .find_map(|effect| match effect {
                AgentEffect::SaveDrafts(drafts) => drafts.key().map(str::to_owned),
                _ => None,
            })
            .unwrap();
        m.agent.handle_event(AgentEvent::DraftStorage {
            key: Some(key.clone()),
            saved: true,
        });
        key
    });
    let failed = || AgentEvent::Error {
        code: "storage-error".into(),
        message: "Could not read this message.".into(),
        request: Some(key.clone()),
    };
    deliver_event(&view, win, failed());
    assert!(model.read_with(win, |m, _| m.agent.render_snapshot().checking_receipt));
    deliver_event(&view, win, failed());
    assert_send(win, false, "Check delivery before sending another message");
    for draft in ["", "An edit"] {
        win.simulate_keystrokes("ctrl-a backspace");
        if !draft.is_empty() {
            win.simulate_input(draft);
        }
        assert!(has(win, Role::Alert, "Delivery unconfirmed."));
        assert!(has(win, Role::Button, "Check delivery"));
        assert_send(win, false, "Check delivery before sending another message");
        click_drawer_control(&view, win, "check-delivery");
        assert!(!has(win, Role::Button, "Check delivery"));
        assert!(has(
            win,
            Role::Status,
            "Checking whether Lever saved the first message…"
        ));
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| {
            assert!(m.agent.render_snapshot().checking_receipt);
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.current_draft(), draft);
        });
        if draft.is_empty() {
            deliver_event(&view, win, failed());
        }
    }
    win.simulate_keystrokes("ctrl-n");
    win.simulate_input("Other draft");
    assert!(has(win, Role::Status, "Checking delivery of another message…"));
    deliver_event(&view, win, failed());
    assert!(has(win, Role::Alert, "Another message’s delivery is unconfirmed."));
    assert!(!has(win, Role::Alert, "Delivery unconfirmed."));
    click_drawer_control(&view, win, "check-delivery");
    assert!(has(win, Role::Status, "Checking delivery of another message…"));
    deliver_event(&view, win, AgentEvent::DraftResolved { key, thread: None });
    assert!(!has(win, Role::Button, "Check delivery"));
    assert!(!has(win, Role::Alert, "Another message’s delivery is unconfirmed."));
    assert_send(win, true, "Send message · Enter");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Other draft");
        assert!(
            m.agent
                .render_snapshot()
                .unsent_threads
                .iter()
                .any(|draft| draft.text == "An edit")
        );
    });
}

#[gpui::test]
fn returning_from_the_sidebar_restores_the_caret_or_the_transcript(cx: &mut TestAppContext) {
    bind(cx);
    for (writing, resize) in [(true, false), (false, false), (true, true), (false, true)] {
        let model = super::child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 960., false, cx));
        win.simulate_resize(size(px(960.), px(740.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this");
        win.simulate_keystrokes("shift-left shift-left shift-left shift-left");
        if !writing {
            win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        }
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).navigation().focused(w).is_some()));
        if resize {
            win.simulate_resize(size(px(427.), px(740.)));
        } else {
            win.simulate_keystrokes("alt-left");
        }
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            assert_eq!(v.input.focus_handle(cx).is_focused(w), writing);
            assert_eq!(v.focus.is_focused(w), !writing);
        });
        if writing {
            win.simulate_input("writing");
            model.read_with(win, |m, _| {
                assert_eq!(m.agent.current_draft(), "Keep writing");
                assert!(!m.agent.state().sending());
            });
        }
    }
}

#[gpui::test]
fn offline_navigation_skips_opening_threads_and_keeps_their_details_available(cx: &mut TestAppContext) {
    bind(cx);
    let model = super::child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 960., false, cx));
    win.simulate_resize(size(px(960.), px(740.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    deliver_event(&view, win, AgentEvent::Disconnected);
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    for key in ["home", "down", "end", "up", "down", "enter", "tab", "shift-tab"] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, focused) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert!(!focused.is_disabled(), "{key} landed on {:?}", focused.label());
        if key == "enter" {
            assert_eq!(focused.label(), Some("Details for Review the work"));
            assert_eq!(focused.is_expanded(), Some(true));
        }
    }
    assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("parent")));
}

#[gpui::test]
fn a_narrowing_sidebar_keeps_a_search_or_rename_visible_and_editable(cx: &mut TestAppContext) {
    bind(cx);
    for rename in [false, true] {
        let model = super::child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 960., false, cx));
        win.simulate_resize(size(px(960.), px(740.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Unsent");
        win.run_until_parked();
        if rename {
            win.update(|w, cx| view.update(cx, |v, cx| v.start_rename("parent".into(), w, cx)));
            win.run_until_parked();
        } else {
            click_drawer_control(&view, win, "filter");
        }
        win.simulate_input("Sharp");
        win.run_until_parked();
        let target = if rename { "thread-rename" } else { "filter" };
        assert!(control_bounds(&view, win, target).is_some(), "wide {target}");
        win.simulate_resize(size(px(427.), px(740.)));
        win.run_until_parked();
        assert!(
            model.read_with(win, |m, _| m.agent.state().list_view()),
            "list {target}"
        );
        assert!(control_bounds(&view, win, target).is_some(), "narrow {target}");
        win.simulate_input(" eyes");
        win.update(|w, cx| {
            let v = view.read(cx);
            let field = if rename { &v.rename_input } else { &v.filter_input };
            assert!(field.focus_handle(cx).is_focused(w), "{target}");
            assert_eq!(field.read(cx).text(), "Sharp eyes", "{target}");
        });
        if rename {
            win.simulate_keystrokes("escape");
        } else {
            win.simulate_keystrokes("ctrl-a backspace");
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert!(!has(win, Role::Status, "Opening thread…"), "{target}");
        assert!(has(win, Role::Heading, "Review the work"), "{target}");
        win.simulate_input(" draft");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Unsent draft", "{target}");
            assert!(!m.agent.state().sending());
        });
    }
}

#[gpui::test]
fn opening_a_thread_keeps_the_composer_in_place_until_its_controls_are_ready(cx: &mut TestAppContext) {
    bind(cx);
    for width in [340., 428., 600., 1080.] {
        let model = super::child_drawer(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(740.)));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"First note"},{"thread":"other","title":"Other note","state":"done","turns":1}
            ]}),
        );
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        click_drawer_control(&view, win, "thread:other");
        assert!(has(win, Role::Status, "Opening thread…"));
        let composer = win.debug_bounds("composer-surround").unwrap();
        let send = control_bounds(&view, win, "send").unwrap();
        let new = control_bounds(&view, win, "new-thread");
        let title = win.debug_bounds("current-thread-title").unwrap();
        for id in ["picker", "mode", "attach-files", "share-clipboard"] {
            assert!(control_bounds(&view, win, id).is_none(), "{width} exposed {id}");
        }
        let path = control_bounds(&view, win, "reference-files");
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"other","mode":"ask-first","model":"example",
                "turns":[{"turn":1,"message":"Start here","answer":"Done","state":"done"}]}),
        );
        assert!(control_bounds(&view, win, "picker").is_some());
        assert_eq!(win.debug_bounds("composer-surround"), Some(composer), "{width}");
        assert_eq!(control_bounds(&view, win, "send"), Some(send), "{width}");
        let ready = control_bounds(&view, win, "reference-files").unwrap();
        assert!(
            path.is_none_or(|bounds| bounds == ready),
            "{width} moved the file picker"
        );
        assert_eq!(control_bounds(&view, win, "new-thread"), new, "{width}");
        assert_eq!(win.debug_bounds("current-thread-title"), Some(title), "{width}");
    }
}

#[gpui::test]
fn a_filtered_sidebar_keeps_the_writers_place_when_they_change_threads(cx: &mut TestAppContext) {
    bind(cx);
    let model = super::child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 960., false, cx));
    win.simulate_resize(size(px(960.), px(740.)));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"First note"},{"thread":"other","title":"Other note"}
        ]}),
    );
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Carry on");
    win.run_until_parked();
    click_drawer_control(&view, win, "filter");
    win.simulate_input("note");
    win.run_until_parked();
    for (thread, title) in [("other", "Other note"), ("parent", "First note")] {
        click_drawer_control(&view, win, &format!("thread:{thread}"));
        assert!(has(win, Role::Status, "Opening thread…"));
        assert!(has(win, Role::Heading, title), "opening {thread}");
        assert!(!has(win, Role::Heading, "New thread"));
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":thread,
            "turns":[{"turn":1,"message":"Start here","answer":"Done","state":"done"}]}),
        );
        assert!(has(win, Role::Heading, title), "opened {thread}");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w), "{thread}"));
    }
    win.simulate_input(" here");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Carry on here");
        assert_eq!(m.agent.state().thread(), Some("parent"));
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn a_sidebar_without_matches_takes_ctrl_l_in_its_filter(cx: &mut TestAppContext) {
    bind(cx);
    let model = super::child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 960., false, cx));
    win.simulate_resize(size(px(960.), px(740.)));
    win.run_until_parked();
    click_drawer_control(&view, win, "filter");
    win.simulate_input("no such title");
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Draft");
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    win.update(|w, cx| {
        assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w));
        assert_eq!(model.read(cx).agent.state().thread(), Some("parent"));
    });
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    win.update(|w, cx| assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w)));
    assert!(control_bounds(&view, win, "thread:parent").is_some());
    win.simulate_keystrokes("alt-left");
    win.simulate_input(" text");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Draft text"
    );
}

#[gpui::test]
fn threads_returns_to_the_same_draft_by_key_and_pointer_without_sending(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 340., false, cx));
    win.simulate_resize(size(px(340.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep this");
    win.simulate_keystrokes("shift-left shift-left shift-left shift-left");
    let original = model.read_with(win, |m, _| m.agent.render_snapshot().active_unsent.clone().unwrap());
    for pointer in [false, true] {
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
        assert!(has(win, Role::Button, "Back to where you left off"));
        let back = control_bounds(&view, win, "list-back").unwrap();
        assert!(back.size.width >= px(24.) && back.size.height >= px(24.));
        if pointer {
            click_drawer_control(&view, win, "list-back");
        } else {
            win.simulate_keystrokes("alt-left");
        }
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| {
            assert!(!m.agent.state().list_view());
            assert_eq!(m.agent.render_snapshot().active_unsent.as_ref(), Some(&original));
            assert_eq!(m.agent.current_draft(), "Keep this");
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.render_snapshot().unsent_threads.len(), 1);
        });
    }
    win.simulate_input("writing");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep writing"
    );
}

#[gpui::test]
fn the_picker_reserves_the_current_harness_and_waits_for_effort_levels(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 340., false, cx));
    win.simulate_resize(size(px(340.), px(320.)));
    click_drawer_control(&view, win, "picker");
    let model_row = |win: &mut VisualTestContext| control_bounds(&view, win, "picker-model:zen/big-pickle").unwrap();
    let before = model_row(win);
    assert!(has(win, Role::Status, "Effort, Checking…"));
    assert!(!has(win, Role::Status, "Effort, No levels listed"));
    assert!(has(win, Role::Status, "Current harness, OpenCode"));
    assert!(control_bounds(&view, win, "picker-harness:opencode").is_none());
    deliver_event(&view, win, AgentEvent::Instances(serde_json::from_value(json!({"instances":[
        {"id":"opencode","name":"OpenCode","kind":"opencode","program":"opencode","enabled":true,"state":"signed-in"}
    ]})).unwrap()));
    assert!(control_bounds(&view, win, "picker-harness:opencode").is_some());
    deliver(
        &view,
        win,
        json!({"reply":"models","instance":"opencode","supported":true,
            "models":[{"id":"zen/big-pickle","name":"Big Pickle"}],"default":"zen/big-pickle"}),
    );
    assert_eq!(model_row(win), before);
    deliver_event(
        &view,
        win,
        AgentEvent::Efforts {
            instance: Some("opencode".into()),
            model: "zen/big-pickle".into(),
            efforts: vec![],
        },
    );
    assert!(has(win, Role::Status, "Effort, No levels listed"));
    assert!(!has(win, Role::Status, "Effort, Checking…"));
    assert_eq!(model_row(win), before);
}
