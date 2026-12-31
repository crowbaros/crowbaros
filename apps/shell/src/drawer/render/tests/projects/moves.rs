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
fn a_saved_thread_waiting_for_project_metadata_does_not_offer_draft_actions(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 427., 750.);
    let model = view.read_with(win, |v, _| v.model.clone());
    for scale in [11, 13, 20] {
        model.update(win, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = super::super::text_size(scale);
            m.themes = Some(catalog);
        });
        deliver(&view, win, json!({"event":"threads", "threads":[]}));
        let bubble = win.debug_bounds("bubble-turn-user-1").unwrap();
        assert!(!has(win, Role::Button, "Add project"));
        assert!(!has(win, Role::Label, "No project"));
        assert!(control_bounds(&view, win, "move-thread").is_none());
        assert!(control_bounds(&view, win, "side").is_some());
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{"thread":"first","project":"one","title":"Book plans","turns":1}]}),
        );
        assert!(control_bounds(&view, win, "move-thread").is_some());
        assert_eq!(win.debug_bounds("bubble-turn-user-1"), Some(bubble), "{scale:?}");
    }
}

#[gpui::test]
fn the_header_names_side_when_there_is_room_and_leaves_the_title_readable(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 750.);
    for width in [360., 399., 400., 420., 427., 456., 480., 519., 520.] {
        win.simulate_resize(size(px(width), px(750.)));
        win.run_until_parked();
        let side = control_bounds(&view, win, "side").unwrap();
        assert!(has(win, Role::Button, "Ask in Side"));
        let mover = control_bounds(&view, win, "move-thread").unwrap();
        let composer = win.debug_bounds("composer-surround").unwrap();
        assert_eq!(
            mover.right(),
            composer.right() + px(7.),
            "{width}: {mover:?} {composer:?}"
        );
        assert!(side.size.width >= px(24.) && side.size.height >= px(24.));
        let title = win.debug_bounds("current-thread-title").unwrap();
        let readable = (width - 280_f32).clamp(80., 160.);
        assert!(
            title.size.width >= px(readable) && title.right() <= side.left(),
            "{width}: {title:?} {side:?}"
        );
        if width >= 520. {
            assert!(side.size.width > px(64.), "{width}: {side:?}");
        } else {
            assert!(side.size.width > px(28.), "{width}: {side:?} {title:?}");
        }
        let new_thread = control_bounds(&view, win, "new-thread").unwrap();
        let more = control_bounds(&view, win, "thread-more").unwrap();
        let pop = control_bounds(&view, win, "pop-out").unwrap();
        let close = control_bounds(&view, win, "close").unwrap();
        assert!(side.right() <= new_thread.left() && new_thread.right() <= more.left());
        assert!(more.right() + px(8.) <= pop.left() && pop.right() <= close.left() && close.right() <= px(width));
    }
}

#[gpui::test]
fn side_keeps_the_folder_and_title_room_at_large_text_in_a_narrow_header(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 960.);
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active.text_size = super::super::text_size(20);
        m.themes = Some(catalog);
    });
    let path = "/work/Books/Notes/chapters/bridge-and-footpath/revisions";
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"first","title":"Book plans","cwd":path}]}),
    );
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"first","title":"Book plans","cwd":path,"turns":[
            {"turn":1,"state":"done","message":"Book notes","answer":"Ready"}
        ]}),
    );
    let side = control_bounds(&view, win, "side").unwrap();
    let folder = win.debug_bounds("current-thread-folder").unwrap();
    let title = win.debug_bounds("current-thread-title").unwrap();
    assert!(has(win, Role::Button, "Ask in Side") && has(win, Role::Label, path));
    assert!(title.right() <= side.left() && folder.right() <= side.left());
    assert!(
        title.size.width >= px(128.) && folder.size.width >= px(128.),
        "{title:?}, {folder:?}"
    );
    assert!(side.size.width <= px(28.) && side.size.width >= px(24.), "{side:?}");
}

#[gpui::test]
fn a_shortened_heading_exposes_the_current_full_name_under_a_stationary_pointer(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 760.);
    let first = "Check the first chapter about the bridge and the footpath through the old town";
    let second = "Check the last chapter about the bridge and the footpath through the old town";
    let resume = |win: &mut VisualTestContext, title: &str| {
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"first","title":title,"cwd":"/work/Books/Notes","turns":[
                {"turn":1,"state":"done","message":"Book notes","answer":"Ready"}
            ]}),
        );
    };
    const BEFORE: &str = "Tip: Check the first chapter about the bridge and the footpath through the old town";
    const AFTER: &str = "Tip: Check the last chapter about the bridge and the footpath through the old town";
    resume(win, first);
    let title = win.debug_bounds("current-thread-title").unwrap();
    win.simulate_mouse_move(title.center(), None, Default::default());
    show_tip(win);
    let tip = win.debug_bounds(BEFORE).unwrap();
    assert!(tip.left() >= px(0.) && tip.right() <= px(360.), "{tip:?}");
    assert!(tip.size.height > px(32.), "{tip:?}");
    assert!(has(win, Role::Heading, first));
    resume(win, second);
    show_tip(win);
    assert!(win.debug_bounds(BEFORE).is_none());
    assert!(win.debug_bounds(AFTER).is_some());
    assert!(has(win, Role::Heading, second));
}

#[gpui::test]
fn a_shortened_folder_has_its_own_wrapped_hint_below_the_title(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 760.);
    let path = "/work/Books/Notes/chapters/bridge-and-footpath/revisions/second/source";
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"first","title":"Book plans","cwd":path}]}),
    );
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"first","title":"Book plans","cwd":path,"turns":[
            {"turn":1,"state":"done","message":"Book notes","answer":"Ready"}
        ]}),
    );
    assert!(has(win, Role::Label, path));
    let folder = win.debug_bounds("current-thread-folder").unwrap();
    assert!(folder.top() >= win.debug_bounds("current-thread-title").unwrap().bottom());
    win.simulate_mouse_move(folder.center(), None, Default::default());
    show_tip(win);
    let tip = win
        .debug_bounds("Tip: /work/Books/Notes/chapters/bridge-and-footpath/revisions/second/source")
        .unwrap();
    assert!(tip.left() >= px(0.) && tip.right() <= px(360.), "{tip:?}");
    assert!(tip.size.height > px(32.), "{tip:?}");
}

#[gpui::test]
fn returning_needs_a_live_unlocked_visit_to_this_thread(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 760.);
    let model = view.read_with(win, |v, _| v.model.clone());
    for (connected, locked, visiting) in [
        (false, false, "first"),
        (true, true, "first"),
        (true, false, "other"),
        (true, false, "first"),
    ] {
        for id in 0..=9 {
            model.update(win, |m, _| {
                m.snapshot.connected = connected;
                m.snapshot.locked = locked;
                m.snapshot.workspace = id;
                m.snapshot.visiting = Some(visiting.into());
            });
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            let available = connected && !locked && visiting == "first" && id > 0;
            assert_eq!(control_bounds(&view, win, "agent-workspace").is_some(), available);
            if available {
                assert!(has(win, Role::Button, &format!("Return to workspace {id}")));
            }
        }
    }
}

#[gpui::test]
fn the_return_button_grows_whole_beside_larger_text(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 760.);
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.snapshot.connected = true;
        m.snapshot.workspace = 4;
        m.snapshot.visiting = Some("first".into());
    });
    for pixels in crate::ui::text_sizes::WALK {
        let p = crate::ui::text_sizes::set(&model, pixels, win);
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let side = p.grow(crate::tokens::CONTROL) - px(2.);
        assert_eq!(
            control_bounds(&view, win, "agent-workspace").map(|button| button.size),
            Some(size(side, side)),
            "{pixels}"
        );
    }
}

#[gpui::test]
fn the_thread_title_stays_readable_beside_workspace_and_access_controls(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 760.);
    let model = view.read_with(win, |v, _| v.model.clone());
    model.update(win, |m, _| {
        m.snapshot.connected = true;
        m.snapshot.clients = vec![crate::compositor::Client {
            thread: Some("first".into()),
            ..Default::default()
        }];
    });
    for root in [true, false] {
        model.update(win, |m, _| {
            m.agent.handle_intent(AgentIntent::RootState {
                yolo: false,
                until: None,
                allowances: if root { vec!["first".into()] } else { vec![] },
            });
        });
        for width in [
            360., 392., 399., 400., 427., 488., 519., 520., 760., 808., 812., 888., 920., 951., 952., 1024.,
        ] {
            win.simulate_resize(size(px(width), px(760.)));
            win.run_until_parked();
            let title = win.debug_bounds("current-thread-title").unwrap();
            assert!(title.size.width >= px(80.), "{width} root {root}: {title:?}");
            let more = control_bounds(&view, win, "thread-more").is_some();
            let copies = control_bounds(&view, win, "manage-copies").is_some();
            assert_ne!(more, copies, "{width} root {root}");
            let mut last = title.right();
            for key in [
                "side",
                "new-thread",
                "agent-workspace",
                "root-allowance",
                "manage-copies",
                "thread-more",
                "pop-out",
                "close",
            ] {
                if width >= 760. && key == "new-thread" {
                    continue;
                }
                let Some(control) = control_bounds(&view, win, key) else {
                    assert!(matches!(key, "thread-more" | "manage-copies") || (key == "root-allowance" && !root));
                    continue;
                };
                assert!(
                    control.left() >= last && control.right() <= px(width),
                    "{width} {key}: {last:?} {control:?}"
                );
                last = control.right();
            }
        }
    }
}

#[gpui::test]
fn project_and_move_are_separate_controls_with_matching_shortcuts(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 680.);
    let bounds = |win: &mut VisualTestContext, id: &str| {
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let mut targets = frame.controls.iter().filter(|(key, _, _)| key == id);
            let target = targets.next().unwrap_or_else(|| panic!("Missing {id}")).1;
            assert!(targets.next().is_none(), "Duplicate {id}");
            target
        })
    };
    let inspect = bounds(win, "project:one");
    let change = bounds(win, "move-thread");
    assert!(inspect.right() <= change.left() && change.right() <= px(360.));
    for (id, keys, title) in [
        ("project:one", "ctrl-shift-p", "Books"),
        ("move-thread", "ctrl-shift-m", "Move or start fresh in…"),
    ] {
        click_drawer_control(&view, win, id);
        assert!(has(win, Role::Dialog, title));
        assert!(control_bounds(&view, win, "project-back").is_none());
        win.simulate_keystrokes("escape");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_keystrokes(keys);
        assert!(has(win, Role::Dialog, title));
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn a_long_project_name_keeps_move_in_place_and_exposes_renames_under_the_pointer(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 480.);
    let target = control_bounds(&view, win, "move-thread").unwrap();
    let point = control_bounds(&view, win, "project:one").unwrap().center();
    win.simulate_mouse_move(point, None, Default::default());
    show_tip(win);
    let name = "A complete guide to the islands of the Pacific Northwest";
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[
            {"id":"one","name":name,"primary":"/work/Books"}
        ]}),
    );
    show_tip(win);
    let project = control_bounds(&view, win, "project:one").unwrap();
    assert!(project.size.height <= target.size.height, "{project:?} {target:?}");
    assert_eq!(control_bounds(&view, win, "move-thread").unwrap(), target);
    assert!(has(win, Role::Button, &format!("Project {name}, /work/Books")));
    let tip =
        "Tip: A complete guide to the islands of the Pacific Northwest\n/work/Books\nProject details (Ctrl+Shift+P)";
    let bounds = win.debug_bounds(tip).unwrap();
    assert!(bounds.left() >= px(0.) && bounds.right() <= px(360.));
}

#[gpui::test]
fn the_move_button_stays_put_when_a_thread_has_no_project(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 360., 680.);
    let target = control_bounds(&view, win, "move-thread").unwrap();
    let name = win.debug_bounds("thread-project-name").unwrap().left();
    for archived in [false, true] {
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{
                "thread":"first","title":"Book plans","cwd":"/work","turns":1,"state":"done","archived":archived
            }]}),
        );
        assert_eq!(
            has(win, Role::Button, "Move conversation or start fresh from an excerpt"),
            !archived
        );
        assert_eq!(control_bounds(&view, win, "move-thread"), (!archived).then_some(target));
        if archived {
            assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().list_view()));
            assert!(win.debug_bounds("thread-project-name").is_none());
        } else {
            assert!(has(win, Role::Label, "No project"));
            assert_eq!(win.debug_bounds("thread-project-name").unwrap().left(), name);
        }
        for keys in ["ctrl-shift-p", "ctrl-shift-m"] {
            win.simulate_keystrokes(keys);
            assert_eq!(has(win, Role::Dialog, "Move or start fresh in…"), !archived);
            if !archived {
                win.simulate_keystrokes("escape");
            }
        }
        if !archived {
            click_drawer_control(&view, win, "move-thread");
            assert!(has(win, Role::Dialog, "Move or start fresh in…"));
            win.simulate_keystrokes("escape");
        }
    }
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
fn pressing_a_disabled_project_action_cannot_retry_a_failed_request(cx: &mut TestAppContext) {
    for (keys, control) in [
        ("ctrl-shift-m down enter enter", "move-conversation"),
        ("ctrl-shift-p up enter enter", "confirm-recovery"),
    ] {
        let (view, win) = opened(cx, 427., 920.);
        win.simulate_keystrokes(keys);
        let saving = |win: &mut VisualTestContext| view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving);
        assert!(saving(win), "{control}");
        let point = control_bounds(&view, win, control).unwrap().center();
        win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        deliver(
            &view,
            win,
            json!({"reply":"error","code":"project-error","message":"Folder is missing."}),
        );
        assert!(!saving(win));
        assert!(control_bounds(&view, win, control).unwrap().contains(&point));
        win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(!saving(win), "{control}");
        assert!(has(win, Role::Alert, "Folder is missing."));
        click_drawer_control(&view, win, control);
        assert!(saving(win), "{control}");
    }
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

#[gpui::test]
fn a_single_project_folder_labels_the_group_and_all_actions_fit_together(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 340., 480.);
    win.simulate_keystrokes("ctrl-shift-p");
    let area = view.read_with(win, |v, _| v.project_row.scroll.bounds());
    assert!(has(win, Role::Label, "Primary folder: /work/Books"));
    for (key, label) in [
        (
            "project-source:add-folder",
            "Add folder, Include another existing folder",
        ),
        ("project-new-thread:one", "New thread in Books, /work/Books"),
        ("project-files:one:0", "Open in Files, /work/Books"),
        ("project-terminal:one:0", "Open terminal here, /work/Books"),
        ("recover-folder:/work/Books", "Recover folder, /work/Books"),
    ] {
        assert!(has(win, Role::Button, label), "{label}");
        let bounds = control_bounds(&view, win, key).unwrap();
        assert!(
            area.top() <= bounds.top()
                && bounds.bottom() <= area.bottom()
                && (px(32.)..=px(42.)).contains(&bounds.size.height),
            "{label}: {bounds:?} in {area:?}"
        );
    }
    win.simulate_keystrokes("up enter");
    assert!(has(win, Role::Dialog, "Recover project folder"));
    win.simulate_keystrokes("escape");
    click_drawer_control(&view, win, "project-new-thread:one");
    assert!(view.read_with(win, |v, cx| {
        v.model
            .read(cx)
            .agent
            .state()
            .draft_project()
            .is_some_and(|project| project.id == "one")
    }));
}

#[gpui::test]
fn distinct_folder_names_keep_the_actions_grouped_and_the_full_paths_available(cx: &mut TestAppContext) {
    assert!(
        gpui::AssetSource::load(&crate::ui::Assets, "refresh")
            .unwrap()
            .is_some()
    );
    let (view, win) = opened(cx, 427., 960.);
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[
            {"id":"one","name":"Books","primary":"/work/Books","folders":["/reference/Maps"],
             "folder_identities":{"/work/Books":"1:1","/reference/Maps":"1:2"}}
        ]}),
    );
    win.simulate_keystrokes("ctrl-shift-p");
    let mut previous = control_bounds(&view, win, "project-new-thread:one").unwrap().bottom();
    for (index, kind, path) in [(0, "Primary", "/work/Books"), (1, "Additional", "/reference/Maps")] {
        assert!(has(win, Role::Label, &format!("{kind} folder: {path}")));
        for (id, name) in [
            (format!("project-files:one:{index}"), "Open in Files"),
            (format!("project-terminal:one:{index}"), "Open terminal here"),
            (format!("recover-folder:{path}"), "Recover folder"),
        ] {
            assert!(has(win, Role::Button, &format!("{name}, {path}")));
            let bounds = control_bounds(&view, win, &id).unwrap();
            assert!((px(32.)..=px(42.)).contains(&bounds.size.height), "{id}: {bounds:?}");
            let gap = bounds.top() - previous;
            if name == "Open in Files" {
                assert!(gap >= px(8.), "{id}: {gap:?}");
            } else {
                assert!(gap < px(8.), "{id}: {gap:?}");
            }
            previous = bounds.bottom();
        }
    }
    let target = control_bounds(&view, win, "project-terminal:one:1").unwrap();
    let mut edge = None;
    for key in [
        "folder-target:project-files:one:0:Books",
        "folder-target:project-terminal:one:0:Books",
        "folder-target:recover-folder:/work/Books:Books",
        "folder-target:project-files:one:1:Maps",
        "folder-target:project-terminal:one:1:Maps",
        "folder-target:recover-folder:/reference/Maps:Maps",
    ] {
        let text = win.debug_bounds(key).unwrap_or_else(|| panic!("Missing {key}"));
        assert!(
            text.right() < target.right() && text.left() > target.center().x,
            "{key}: {text:?}"
        );
        assert_eq!(*edge.get_or_insert(text.right()), text.right());
    }
    win.simulate_mouse_move(target.center(), None, Default::default());
    show_tip(win);
    assert!(win.debug_bounds("Tip: Open terminal here, /reference/Maps").is_some());
}

#[gpui::test]
fn a_narrow_project_menu_falls_back_to_paths_only_where_the_folder_name_would_be_unclear(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    for (scale, named) in [(11, true), (13, true), (15, true), (20, false)] {
        let (view, win) = opened(cx, 340., 930.);
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = super::super::text_size(scale);
            m.themes = Some(catalog);
        });
        deliver(
            &view,
            win,
            json!({"event":"projects","projects":[
                {"id":"one","name":"Books","primary":"/work/Books",
                 "folders":["/old/books","/drafts/Reference notes for the northern crossing","/work/Map"]}
            ]}),
        );
        win.simulate_keystrokes("ctrl-shift-p up");
        visible(&view, win, "project-terminal:one:3");
        assert_eq!(
            win.debug_bounds("folder-target:project-terminal:one:3:Map").is_some(),
            named,
            "{scale}"
        );
        assert!(has(win, Role::Button, "Open terminal here, /work/Map"), "{scale}");
        for (index, path) in [
            "/work/Books",
            "/old/books",
            "/drafts/Reference notes for the northern crossing",
        ]
        .iter()
        .enumerate()
        .rev()
        {
            assert!(
                has(win, Role::Button, &format!("Open terminal here, {path}")),
                "{scale}: {path}"
            );
            let key = format!("project-terminal:one:{index}");
            win.simulate_keystrokes("up up");
            visible(&view, win, &key);
            let row = control_bounds(&view, win, &key).unwrap();
            assert!(
                row.size.height >= px(50.) && row.right() <= px(340.),
                "{key} at {scale}: {row:?}"
            );
        }
    }
}

#[gpui::test]
fn matching_folder_names_keep_their_paths_next_to_their_project_actions(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 427., 960.);
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[
            {"id":"one","name":"Books","primary":"/work/Books","folders":["/reference/Books"]}
        ]}),
    );
    win.simulate_keystrokes("ctrl-shift-p");
    for (index, path) in ["/work/Books", "/reference/Books"].iter().enumerate() {
        for (kind, name) in [("files", "Open in Files"), ("terminal", "Open terminal here")] {
            assert!(has(win, Role::Button, &format!("{name}, {path}")));
            let id = format!("project-{kind}:one:{index}");
            let bounds = control_bounds(&view, win, &id).unwrap();
            assert!(bounds.size.height >= px(50.), "{name}, {path}: {bounds:?}");
        }
    }
}

#[gpui::test]
fn shared_recovery_distinguishes_same_named_hidden_owners(cx: &mut TestAppContext) {
    let (view, win) = opened(cx, 427., 920.);
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[],"hidden":[
            {"id":"one","name":"Books","primary":"/work/Books","folders":["/shared"],"folder_identities":{"/work/Books":"1:1","/shared":"1:3"}},
            {"id":"two","name":"Books","primary":"/other/Books","folders":["/shared"],"folder_identities":{"/other/Books":"1:2","/shared":"1:3"}}
        ]}),
    );
    win.simulate_keystrokes("ctrl-p up enter enter");
    click_drawer_control(&view, win, "recover-folder:/shared");
    assert!(has(
        win,
        Role::Group,
        "work/Books, other/Books · /shared\nYou can still read the saved conversations."
    ));
}
