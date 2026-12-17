use super::*;
use crate::drawer::selection::{SelectionPoint, ThreadSelection};

fn opened(cx: &mut TestAppContext, width: f32, height: f32) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(height)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"reply":"projects","home":"/home/person","projects":[
            {"id":"one","name":"Books","primary":"/work/Books","folder_identities":{"/work/Books":"1:1"}},
            {"id":"two","name":"Books","primary":"/other/Books","folder_identities":{"/other/Books":"1:2"}}
        ]}),
    );
    deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{
            "thread":"first","title":"Book plans","project":"one","cwd":"/work/Books/Notes","turns":1,"state":"done"
        }]}),
    );
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"first","title":"Book plans","cwd":"/work/Books/Notes","turns":[
            {"turn":1,"state":"done","message":"Private question","answer":"Chosen words and private material"}
        ]}),
    );
    (view, win)
}

fn visible(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) {
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let area = v.project_row.scroll.bounds();
        let bounds = frame
            .controls
            .iter()
            .find(|(name, ..)| name == id)
            .unwrap_or_else(|| panic!("Missing {id}"))
            .1;
        assert!(
            bounds.top() >= area.top() && bounds.bottom() <= area.bottom() && bounds.right() <= area.right(),
            "{id} at {bounds:?} in {area:?}"
        );
    });
}

#[gpui::test]
fn a_side_has_no_move_control(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 640.);
    let label = "Move conversation or start fresh from an excerpt";
    assert!(has(win, Role::Button, label));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{
            "thread":"first","title":"Book plans","project":"one","cwd":"/work/Books/Notes","turns":1,"state":"done",
            "side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"}
        }]}),
    );
    assert!(!has(win, Role::Button, label));
    win.simulate_keystrokes("ctrl-shift-m");
    assert!(!has(win, Role::Dialog, "Move or start fresh in…"));
}

#[gpui::test]
fn a_selected_passage_opens_a_fresh_draft_by_keyboard_and_keeps_the_first_keystroke(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 640.);
    assert!(has(
        win,
        Role::Button,
        "Move conversation or start fresh from an excerpt"
    ));
    win.update(|_, cx| {
        view.update(cx, |v, _| {
            let segment = v.quotes.last_frame.borrow().scope_segments("md-1")[0].clone();
            assert_eq!(segment.display_text, "Chosen words and private material");
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint {
                    offset: "Chosen words".len(),
                    ..anchor
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
        });
    });
    win.simulate_keystrokes("ctrl-shift-m");
    assert!(has(win, Role::Dialog, "Move or start fresh in…"));
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    win.simulate_input("other");
    assert!(!has(win, Role::Button, "Books, /work/Books"));
    assert!(has(win, Role::Button, "Books, /other/Books"));
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Dialog, "Review destination"));
    visible(&view, win, "move-conversation");
    win.simulate_keystrokes("down");
    visible(&view, win, "start-fresh");
    win.simulate_keystrokes("enter");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_input("Review");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.current_draft(), "Review");
        assert_eq!(agent.state().thread(), None);
        assert_eq!(agent.state().cwd(), Some("/other/Books"));
        assert_eq!(agent.render_snapshot().staged_quotes[0].markdown, "Chosen words");
        assert!(!agent.state().sending());
    });
}

#[gpui::test]
fn reviewing_the_destination_keeps_back_paste_and_undo_within_a_short_drawer(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 480.);
    click_drawer_control(&view, win, "move-thread");
    click_drawer_control(&view, win, "destination:two");
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "Move or start fresh in…"));
    win.simulate_keystrokes("up enter");
    assert!(has(win, Role::Dialog, "Review destination"));
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("Quoted line".into())));
    win.simulate_keystrokes("up");
    visible(&view, win, "project-source:paste-excerpt");
    win.simulate_keystrokes("enter");
    assert!(
        view.read_with(win, |v, cx| matches!(&v.model.read(cx).agent.project().panel,
        ProjectPanel::ReviewMove{excerpt:Some(text),..} if &**text=="Quoted line"))
    );
    visible(&view, win, "move-conversation");
    click_drawer_control(&view, win, "move-conversation");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    deliver(&view, win, json!({"reply":"project-saved","project":null}));
    assert!(has(win, Role::Dialog, "Conversation moved"));
    visible(&view, win, "undo-move");
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    deliver(&view, win, json!({"reply":"project-saved","project":"one"}));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn retry_locate_and_change_remain_reachable_with_errors_and_back(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 620.);
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(has(win, Role::Button, "Recover folder, /work/Books"));
    win.simulate_keystrokes("up enter");
    assert!(has(win, Role::Dialog, "Recover project folder"));
    win.simulate_keystrokes("enter");
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"project-error","message":"Folder is missing."}),
    );
    assert!(has(win, Role::Alert, "Folder is missing."));
    win.simulate_keystrokes("down enter");
    assert!(has(win, Role::Dialog, "Locate folder"));
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work/New","home":"/home/person","identity":"1:3"}),
    );
    win.simulate_keystrokes("ctrl-enter");
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().error.is_some()));
    win.simulate_keystrokes("escape up enter");
    assert!(has(win, Role::Dialog, "Change folder"));
    deliver(
        &view,
        win,
        json!({"reply":"dirs","path":"/work/New","home":"/home/person","identity":"1:3"}),
    );
    win.simulate_keystrokes("ctrl-enter");
    assert!(has(win, Role::Dialog, "Review folder change"));
    visible(&view, win, "confirm-recovery");
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "Recover project folder"));
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "Books"));
}

#[gpui::test]
fn a_long_pasted_excerpt_can_be_reviewed_from_the_keyboard_without_sending(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 480.);
    win.simulate_keystrokes("ctrl-shift-m down enter");
    let excerpt = "Review this passage before sending.\n".repeat(30);
    win.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(excerpt.clone())));
    win.simulate_keystrokes("up enter");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    win.simulate_keystrokes("pagedown");
    let offset = |win: &mut VisualTestContext| view.read_with(win, |v, _| v.project_review_scroll().offset().y);
    assert!(offset(win) < px(0.));
    win.simulate_keystrokes("end");
    view.read_with(win, |v, cx| {
        let scroll = v.project_review_scroll();
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        assert!(matches!(&v.model.read(cx).agent.project().panel,
            ProjectPanel::ReviewMove {excerpt: Some(s), ..} if **s == excerpt));
        assert!(!v.model.read(cx).agent.state().sending());
    });
    win.simulate_keystrokes("home");
    assert_eq!(offset(win), px(0.));
    win.simulate_keystrokes("escape escape");
    assert!(!view.read_with(win, |v, cx| v.model.read(cx).agent.project_form_open()));
}
