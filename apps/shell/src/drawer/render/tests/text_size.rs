// SPDX-License-Identifier: MIT
use super::{
    new_thread_before_inventory,
    projects::{control_bounds, deliver},
    text_size,
    visible_turns::wheel_at,
};
use crate::drawer::{AgentSurface, style};
use crowbar_theme::typography::TextSize;
use gpui::{
    Bounds, Entity, Focusable, Font, FontWeight, Pixels, Role, TestAppContext, TextRun, VisualTestContext, px, size,
};
use serde_json::json;

const WIDTH: f32 = 428.;
const HEIGHT: f32 = 900.;
const TALL: f32 = 2000.;

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let shared = a.intersect(&b);
    shared.size.width > px(0.5) && shared.size.height > px(0.5)
}

fn assert_apart(what: &str, boxes: &[(String, Bounds<Pixels>)]) {
    for (index, (name, bounds)) in boxes.iter().enumerate() {
        assert!(
            bounds.size.width > px(0.) && bounds.size.height > px(0.),
            "{what}: {name} is empty"
        );
        for (other, beside) in &boxes[index + 1..] {
            assert!(
                !overlap(*bounds, *beside),
                "{what}: {name} {bounds:?} overlaps {other} {beside:?}"
            );
        }
    }
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.left() + px(0.5) >= outer.left()
        && inner.right() <= outer.right() + px(0.5)
        && inner.top() + px(0.5) >= outer.top()
        && inner.bottom() <= outer.bottom() + px(0.5)
}

#[gpui::test]
fn the_turns_the_composer_and_the_thread_list_follow_the_text_size_without_overlap_or_clipping(
    cx: &mut TestAppContext,
) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let words = "Check `--version` before the next step and keep every note about the harbor in one place.\n\n```sh\nprintf HARBOR\n```";
    let threads = [
        ("first", "thread-title-first"),
        ("second", "thread-title-second"),
        ("third", "thread-title-third"),
    ];
    let mut smaller: Option<(Pixels, Pixels, Pixels)> = None;
    for stop in [11, 13, 20] {
        let text = text_size(stop);
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = text;
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., WIDTH, false, cx));
        win.simulate_resize(size(px(WIDTH), px(HEIGHT)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"first","title":"Plan the harbor crossing with the whole crew","cwd":"/work/Books","turns":2,"state":"done"},
                {"thread":"second","title":"Check the footnotes","cwd":"/work/Books","turns":1,"state":"done"},
                {"thread":"third","title":"Compare the two drafts of the last chapter","cwd":"/work/Books","turns":1,"state":"done"}
            ]}),
        );
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"first","title":"Plan the harbor crossing with the whole crew","turns":[
                {"turn":1,"state":"done","message":words,"answer":words},
                {"turn":2,"state":"done","message":words,"answer":words}
            ]}),
        );
        win.update(|_, cx| {
            view.read(cx).input.clone().update(cx, |input, cx| {
                input.set_text("The first line of a draft.\nAnd its second line.", cx);
            });
        });
        win.run_until_parked();
        let p = model.read_with(win, |m, _| m.palette());
        assert_eq!(p.text_size(), text);
        let window = Bounds::new(gpui::point(px(0.), px(0.)), size(px(WIDTH), px(HEIGHT)));

        let body = view.read_with(win, |v, _| {
            let area = v.frame.borrow().thread_area.unwrap();
            let frame = v.quotes.last_frame.borrow();
            let mut blocks = Vec::new();
            let mut body = None;
            for scope in ["turn-user-1", "md-1", "turn-user-2", "md-2"] {
                let pieces = frame.scope_segments(scope);
                assert_eq!(pieces.len(), 2, "{scope} at {stop}");
                let prose = &pieces[0].layout.line_layouts()[0].unwrapped_layout;
                let code = &pieces[1].layout.line_layouts()[0].unwrapped_layout;
                assert_eq!(prose.font_size, px(text.scale(style::BODY)), "{scope} at {stop}");
                assert_eq!(code.font_size, px(text.scale(style::SMALL)), "{scope} at {stop}");
                body = Some(prose.font_size);
                for piece in pieces {
                    let rows: usize = piece
                        .layout
                        .line_layouts()
                        .iter()
                        .map(|line| line.wrap_boundaries().len() + 1)
                        .sum();
                    let line = piece.layout.line_height();
                    assert!(
                        line >= prose.font_size.min(code.font_size),
                        "{scope} at {stop}: {line:?}"
                    );
                    assert!(
                        piece.bounds.size.height + px(0.5) >= line * rows as f32,
                        "{scope} at {stop}: {rows} lines of {line:?} in {:?}",
                        piece.bounds
                    );
                    assert!(
                        piece.bounds.left() + px(0.5) >= area.left() && piece.bounds.right() <= area.right() + px(0.5),
                        "{scope} at {stop}: {:?} outside {area:?}",
                        piece.bounds
                    );
                    blocks.push((format!("{scope}:{}", piece.segment_ix), piece.bounds));
                }
            }
            assert_apart(&format!("turns at {stop}"), &blocks);
            body.unwrap()
        });

        let surround = win.debug_bounds("composer-surround").unwrap();
        assert!(inside(surround, window), "{surround:?} at {stop}");
        let scale = win.update(|w, _| w.scale_factor());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let logical = |x0: f64, y0: f64, x1: f64, y1: f64| {
            Bounds::from_corners(
                gpui::point(px(x0 as f32 / scale), px(y0 as f32 / scale)),
                gpui::point(px(x1 as f32 / scale), px(y1 as f32 / scale)),
            )
        };
        let placed = tree.nodes.iter().filter_map(|(_, node)| {
            let rect = node.bounds()?;
            Some((node, logical(rect.x0, rect.y0, rect.x1, rect.y1)))
        });
        let field = placed
            .clone()
            .find(|(node, _)| node.role() == Role::MultilineTextInput)
            .unwrap()
            .1;
        assert!(inside(field, surround), "{field:?} outside {surround:?} at {stop}");
        assert!(
            field.size.height + px(0.5) >= crate::composer::box_height(2, p) - px(6.),
            "{field:?} at {stop}"
        );
        let mut parts = vec![("message".to_owned(), field)];
        parts.extend(
            placed
                .filter(|(node, bounds)| node.role() == Role::Button && inside(*bounds, surround))
                .map(|(node, bounds)| (node.label().unwrap_or_default().to_owned(), bounds)),
        );
        assert!(parts.len() > 3, "{parts:?}");
        assert_apart(&format!("composer at {stop}"), &parts);

        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        let list = view.read_with(win, |v, _| v.list_scroll().bounds());
        let mut rows = Vec::new();
        let mut row_height = px(0.);
        for (thread, title) in threads {
            let row = control_bounds(&view, win, &format!("thread:{thread}")).unwrap();
            let details = control_bounds(&view, win, &format!("thread-details:{thread}")).unwrap();
            let title = win.debug_bounds(title).unwrap();
            assert!(
                inside(row, list) && inside(details, list),
                "{thread} at {stop}: {row:?} {details:?}"
            );
            assert!(inside(title, row), "{thread} at {stop}: {title:?} outside {row:?}");
            assert!(
                title.size.height >= px(text.scale(style::UI)),
                "{thread} at {stop}: {title:?}"
            );
            row_height = row.size.height;
            rows.push((format!("thread:{thread}"), row));
            rows.push((format!("thread-details:{thread}"), details));
        }
        assert_apart(&format!("thread list at {stop}"), &rows);

        if let Some((font, row, composer)) = smaller.replace((body, row_height, field.size.height)) {
            assert!(body > font, "{stop}: {body:?} after {font:?}");
            assert!(row_height >= row && field.size.height >= composer, "{stop}");
            if stop == 20 {
                assert!(row_height > row && field.size.height > composer, "{stop}");
            }
        }
    }
}

const ANSWER: &str = "North of the old mill, past the breakwater and the two red buoys, where the channel bends east toward the light on the far shore, the ferry turns for the landing and the pilot boats wait for the tide to carry them over the bar.";

struct Fit {
    at: String,
    stop: u8,
    shown: TextSize,
    room: TextSize,
    window: Bounds<Pixels>,
}

impl Fit {
    fn new(stop: u8, width: f32, height: f32) -> Self {
        let text = text_size(stop);
        let cramped = height < 560.;
        Self {
            at: format!("{stop} px in {width}×{height}"),
            stop,
            shown: if cramped { text.min(text_size(13)) } else { text },
            room: if cramped { text_size(13) } else { text },
            window: Bounds::new(gpui::point(px(0.), px(0.)), size(px(width), px(height))),
        }
    }

    fn resized(&self, height: f32) -> Self {
        Self::new(self.stop, self.window.size.width.into(), height)
    }

    fn text(&self, designed: f32) -> f32 {
        self.shown.scale(designed)
    }

    fn holds(&self, designed: f32) -> f32 {
        self.room.grow(designed)
    }
}

fn near(a: Pixels, b: f32) -> bool {
    (a - px(b)).abs() <= px(1.)
}

pub(super) fn shaped(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    words: &str,
    size: f32,
    weight: FontWeight,
) -> f32 {
    let face = view.read_with(win, |v, cx| v.palette(cx).interface.font());
    win.update(|w, _| {
        let run = TextRun {
            len: words.len(),
            font: Font { weight, ..face },
            ..Default::default()
        };
        let line = w
            .text_system()
            .shape_line(words.to_owned().into(), px(size), &[run], None);
        f32::from(line.width())
    })
}

struct Nodes(Vec<(Role, String, Bounds<Pixels>)>);

impl Nodes {
    fn shown(win: &mut VisualTestContext) -> Self {
        let scale = win.update(|w, _| w.scale_factor());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        Self(
            tree.nodes
                .iter()
                .filter_map(|(_, node)| {
                    let rect = node.bounds()?;
                    let bounds = Bounds::from_corners(
                        gpui::point(px(rect.x0 as f32 / scale), px(rect.y0 as f32 / scale)),
                        gpui::point(px(rect.x1 as f32 / scale), px(rect.y1 as f32 / scale)),
                    );
                    Some((node.role(), node.label().unwrap_or_default().to_owned(), bounds))
                })
                .collect(),
        )
    }

    fn named(&self, role: Role, name: &str) -> Bounds<Pixels> {
        self.0
            .iter()
            .find(|(found, label, _)| *found == role && label == name)
            .unwrap_or_else(|| panic!("no {role:?} named {name}"))
            .2
    }
}

#[test]
fn a_return_shows_both_the_access_and_messages_in_a_narrow_drawer_at_large_text() {
    use crate::agent::{AgentIntent, slash::Run};
    use crowbar_protocol::lever::TurnDelegate;
    let (mut cx, model) = super::large_text_drawer(new_thread_before_inventory);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(960.)));
    let target = json!({"instance":"work","model":"one","effort":"high"});
    let mut data = target.clone();
    data["access"] = json!("commands");
    data["saved"] = json!({"messages":true,"members":[
        {"target":target,"role":"reviewer","access":"commands","continue_child":"first"}
    ]});
    let delegate: TurnDelegate = serde_json::from_value(data).unwrap();
    let description = delegate.saved.as_ref().unwrap().details();
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::Pick(Run::PickDelegate {
                    prefix: "Check again ".into(),
                    delegate,
                }),
                w,
                cx,
            );
        });
    });
    win.run_until_parked();
    let tools = Nodes::shown(win).named(Role::Label, &description);
    let row = win.debug_bounds("staged-delegate-model").unwrap();
    let remove = control_bounds(&view, win, "remove-staged-delegate").unwrap();
    assert!(inside(tools, win.debug_bounds("staged-material").unwrap()), "{tools:?}");
    assert!(!overlap(tools, row) && !overlap(tools, remove));
    let text = "Read-only commands · Messages on";
    let width = shaped(&view, win, text, text_size(20).scale(style::META), FontWeight::NORMAL);
    assert!(
        tools.size.width >= px(width) || tools.size.height >= row.size.height * 2.,
        "{width} in {tools:?}"
    );
}

#[test]
fn a_team_draft_names_each_access_and_lets_the_person_review_it_without_sending() {
    use crate::agent::AgentEvent;
    let (mut cx, model) = super::large_text_drawer(new_thread_before_inventory);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let draft = "Check @\"/work/reviewer\" ";
    win.simulate_input(&format!("{draft}@second-look"));
    win.run_until_parked();
    let refresh = |win: &mut VisualTestContext| {
        let menu = model.read_with(win, |m, _| m.agent.render_snapshot().menu.unwrap());
        assert_eq!(menu.wants, Some(crate::agent::slash::Wants::DelegateTargets));
        model.update(win, |m, _| {
            let saved = serde_json::from_value(json!({
            "roles":{"work":[{"name":"researcher","requires":"none"}],"reader":[{"name":"reviewer","requires":"none"}]},
            "teams":[{"name":"second-look","members":[{"role":"researcher"},{"role":"reviewer"}]}]
        }))
        .unwrap();
            let models = json!([{"id":"one","efforts":["high"]}]);
            let targets = serde_json::from_value(json!([
            {"instance":"work","name":"Work","status":"available","access":"parent","mode":"ask-first","models":models},
            {"instance":"reader","name":"Reader","status":"available","access":"commands","models":models,
            "why":"Only read-only commands are available.",
            "read_only":{"status":"available","access":["commands"],"messages":true,"models":models}}
        ]))
        .unwrap();
            m.agent.handle_event(AgentEvent::DelegateTargets {
                saved: Some(Box::new(saved)),
                key: m.agent.state().delegate_targets_key(),
                targets,
                parent_mode: "ask-first".into(),
                capacity: None,
            });
        });
        win.update(|w, _| w.refresh());
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    };
    refresh(win);
    for id in [
        "team:second-look",
        "pick:researcher:work:one:high:parent",
        "pick:reviewer:reader:one:high:commands",
    ] {
        assert!(control_bounds(&view, win, id).is_some(), "{id}");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
    }
    let staged = model.read_with(win, |m, _| m.agent.render_snapshot().staged_delegate.unwrap());
    for keyboard in [false, true] {
        let tray = win.debug_bounds("staged-material").unwrap();
        let nodes = Nodes::shown(win);
        let researcher = nodes.named(Role::Label, "researcher · one · Ask first");
        let reviewer = nodes.named(Role::Label, "reviewer · one · Read-only commands · No project edits");
        let lock = win.debug_bounds("team-read-only:1").unwrap();
        assert!(inside(lock, reviewer));
        assert!(win.debug_bounds("team-read-only:0").is_none());
        let review = nodes.named(Role::Button, "Review access");
        let next = win.debug_bounds("team-review-arrow").unwrap();
        assert!(inside(next, review));
        assert!(review.bottom() < researcher.top());
        let remove = control_bounds(&view, win, "remove-staged-delegate").unwrap();
        let rows = [
            ("researcher".into(), researcher),
            ("reviewer".into(), reviewer),
            ("review".into(), review),
            ("remove".into(), remove),
        ];
        assert_apart("team", &rows);
        for (key, bounds) in rows {
            assert!(inside(bounds, tray), "{key}: {bounds:?} in {tray:?}");
        }
        if keyboard {
            super::focus_button(win, "Review access");
            win.simulate_keystrokes("enter");
        } else {
            win.simulate_click(review.center(), Default::default());
        }
        win.run_until_parked();
        refresh(win);
        assert!(control_bounds(&view, win, "member:reviewer").is_some());
        if !keyboard {
            let review = Nodes::shown(win).named(Role::Button, "Review access");
            win.simulate_click(review.center(), Default::default());
            win.run_until_parked();
            assert!(control_bounds(&view, win, "member:reviewer").is_some());
        }
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(control_bounds(&view, win, "member:reviewer").is_none());
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), draft);
            assert_eq!(m.agent.render_snapshot().staged_delegate.as_ref(), Some(&staged));
            assert!(!m.agent.state().sending());
        });
    }
}

#[test]
fn the_delegate_picker_keeps_keyboard_help_in_a_narrow_drawer_at_large_text() {
    let (mut cx, model) = super::large_text_drawer(new_thread_before_inventory);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Review @");
    win.run_until_parked();
    let nodes = Nodes::shown(win);
    let (_, hint, bounds) = nodes
        .0
        .iter()
        .find(|(role, text, _)| *role == Role::Label && text.contains("Enter") && text.contains("Esc"))
        .expect("keyboard help for picking and closing");
    assert_hint_fits(&view, win, hint, *bounds);
}

#[test]
fn a_narrow_role_picker_distinguishes_read_only_projects_from_unreviewed_access_at_large_text() {
    use crate::agent::AgentEvent;
    for (count, warning_id, limited_id) in [
        (1, "target-access-warning:1", "target-access-limited:1"),
        (16, "target-access-warning:16", "target-access-limited:16"),
    ] {
        let (mut cx, model) = super::large_text_drawer(new_thread_before_inventory);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(960.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Check @reviewer");
        win.run_until_parked();
        model.update(win, |m, _| {
            let role = json!([{"name":"reviewer","requires":"none"}]);
            let saved = serde_json::from_value(json!({"roles":{"work":role,"other":role}})).unwrap();
            let models = (0..count)
                .map(|n| json!({"id":format!("model-{n}"),"efforts":["high"]}))
                .collect::<Vec<_>>();
            let target = serde_json::from_value(
                json!({"instance":"work","name":"Work","status":"available","access":"commands",
            "why":"Only read-only commands are available.","models":models,
            "read_only":{"status":"available","access":["commands"],"messages":true,"models":models}}),
            )
            .unwrap();
            let other = serde_json::from_value(json!({
                "instance":"other","name":"Other","status":"available","access":"parent",
                "mode":"unrestricted","why":"No automatic review.",
                "models":[{"id":"writer","efforts":["high"]}]
            }))
            .unwrap();
            m.agent.handle_event(AgentEvent::DelegateTargets {
                saved: Some(Box::new(saved)),
                key: m.agent.state().delegate_targets_key(),
                targets: vec![target, other],
                parent_mode: "auto".into(),
                capacity: None,
            });
        });
        win.update(|w, _| w.refresh());
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let id = "pick:reviewer:work:model-0:high:commands";
        let row = control_bounds(&view, win, id).unwrap();
        let warning = "Read-only commands · No project edits";
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label().is_some_and(|name| name.ends_with(warning)))
        );
        let width = shaped(
            &view,
            win,
            warning,
            text_size(20).scale(style::META),
            FontWeight::NORMAL,
        );
        assert!(px(width) > row.size.width - px(16.));
        let line = view.read_with(win, |v, cx| v.palette(cx).interface.line(16.));
        let detail = win.debug_bounds("target-detail:0").unwrap();
        let mark = win
            .debug_bounds("target-access-limited:0")
            .expect("the project stays read-only");
        assert!(win.debug_bounds("target-access-warning:0").is_none());
        assert!(inside(mark, detail), "{mark:?} in {detail:?}");
        let nodes = Nodes::shown(win);
        let parent = nodes.named(Role::Label, "Parent access · Auto");
        assert!(parent.bottom() <= row.top());
        let (_, hint, bounds) = nodes
            .0
            .iter()
            .find(|(role, text, _)| *role == Role::Label && text.contains("Enter") && text.contains("Esc back"))
            .expect("Escape returns to roles");
        assert_hint_fits(&view, win, hint, *bounds);
        assert!(
            inside(detail, row) && detail.size.height >= line * 2.,
            "{detail:?} in {row:?}"
        );
        for _ in 0..count {
            win.simulate_keystrokes("down");
            win.run_until_parked();
        }
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let other = control_bounds(&view, win, "pick:reviewer:other:writer:high:parent").unwrap();
        let alert = win.debug_bounds(warning_id).unwrap();
        assert!(inside(alert, other), "{alert:?} in {other:?}");
        assert!(win.debug_bounds(limited_id).is_none());
        win.simulate_keystrokes("down");
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let back = control_bounds(&view, win, "team-action:back").unwrap();
        let composer = win.debug_bounds("composer-surround").unwrap();
        assert!(
            back.top() >= px(0.) && back.bottom() < composer.top(),
            "{back:?} {composer:?}"
        );
        if count == 1 {
            assert!(!overlap(back, row));
        }
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(control_bounds(&view, win, "role:reviewer").is_some());
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Check @reviewer"
        );
    }
}

fn assert_hint_fits(view: &Entity<AgentSurface>, win: &mut VisualTestContext, hint: &str, bounds: Bounds<Pixels>) {
    let mono = view.read_with(win, |v, cx| v.palette(cx).mono);
    let width = win.update(|w, _| {
        let run = TextRun {
            len: hint.len(),
            font: crate::theme::literal_font(mono),
            ..Default::default()
        };
        w.text_system()
            .shape_line(hint.to_owned().into(), mono.px(style::META), &[run], None)
            .width()
    });
    assert!(
        width <= bounds.size.width + px(1.),
        "{hint} needs {width:?} in {bounds:?}"
    );
}

#[test]
fn inline_commands_keep_keyboard_help_visible_in_a_narrow_drawer_at_large_text() {
    let (mut cx, model) = super::large_text_drawer(super::child_drawer);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let check = |win: &mut VisualTestContext, expected: &[&str]| {
        win.run_until_parked();
        let nodes = Nodes::shown(win);
        for &key in expected {
            let (_, hint, bounds) = nodes
                .0
                .iter()
                .find(|(role, text, _)| *role == Role::Label && text.contains(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_hint_fits(&view, win, hint, *bounds);
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(360.),
                "{key} {bounds:?}"
            );
        }
    };
    win.simulate_input("Read / here");
    win.simulate_keystrokes("left left left left left");
    let plain = ["↑↓ move", "Tab pick", "Enter send", "Esc close"];
    check(win, &plain[1..]);
    win.simulate_input("delete");
    check(win, &plain);
    win.simulate_keystrokes("down");
    check(win, &["↑↓ move", "Enter pick", "Esc close"]);
    deliver(
        &view,
        win,
        json!({"event":"message","thread":"parent","turn":2,"text":"Check the introduction"}),
    );
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("Read /stop");
    win.simulate_keystrokes("down up");
    check(win, &["↑↓ move", "Enter pick", "Esc close"]);
    let stop = control_bounds(&view, win, "command:stop").unwrap();
    deliver(&view, win, json!({"event":"done","thread":"parent","turn":2}));
    check(win, &["↑↓ move", "Esc close"]);
    assert_eq!(control_bounds(&view, win, "command:stop"), Some(stop));
    deliver(
        &view,
        win,
        json!({"reply":"models","supported":true,"models":[{"id":"example","name":"Example"}],
            "modes":[{"id":"ask-first","name":"Ask first"},{"id":"full-access","name":"Full access"}]}),
    );
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("Keep /mode this");
    win.simulate_keystrokes("left left left left left tab");
    check(win, &["↑↓ move", "Enter pick", "Esc close"]);
    win.simulate_input("zzzzzz");
    check(win, &["Esc close and keep text"]);
    let nodes = Nodes::shown(win);
    for key in ["Enter pick", "↑↓ move", "Enter send"] {
        assert!(
            !nodes
                .0
                .iter()
                .any(|(role, text, _)| *role == Role::Label && text.contains(key)),
            "{key}"
        );
    }
}

fn staged(
    cx: &mut TestAppContext,
    stop: u8,
    (width, height): (f32, f32),
) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    use crate::agent::{AgentIntent, StagedDocument, slash::Run};
    use crowbar_protocol::lever::TurnDelegate;

    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = new_thread_before_inventory(cx);
    model.update(cx, |m, _| {
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active.text_size = text_size(stop);
        m.themes = Some(catalog);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(height)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, json!({"reply":"sent","thread":"first","turn":1}));
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"first","title":"Plan the harbor crossing","turns":[
            {"turn":1,"state":"done","message":"Where is the harbor?","answer":ANSWER},
            {"turn":2,"state":"done","message":"And the landing?","answer":ANSWER},
            {"turn":3,"state":"done","message":"And the pilots?","answer":ANSWER}
        ]}),
    );
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::Pick(Run::PickDelegate {
                    prefix: String::new(),
                    delegate: TurnDelegate {
                        saved: None,
                        access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
                        instance: "work".into(),
                        name: "Claude Code".into(),
                        model: "claude-collection-04".into(),
                        effort: "high".into(),
                    },
                }),
                w,
                cx,
            );
        });
        model.update(cx, |m, _| {
            let (target_key, _) = m.agent.attachment_intake_context();
            m.agent.handle_intent(AgentIntent::StageAttachments {
                target_key,
                images: Vec::new(),
                documents: ["Tides.txt", "Crew.txt"]
                    .into_iter()
                    .map(|name| StagedDocument {
                        id: 0,
                        name: name.into(),
                        path: format!("/work/{name}"),
                        canonical_path: format!("/work/{name}"),
                        size: Some(1_048_576),
                    })
                    .collect(),
                notice: Some("Skipped one folder".into()),
            });
            for (preview, language, comment) in [
                ("Lower the sails", None, "Before noon"),
                ("printf HARBOR", Some("sh"), ""),
                (ANSWER, None, ANSWER),
                ("Keep to the channel", None, "Ask the pilot"),
                ("Anchor by dusk", None, ""),
                ("Count the crew", None, ""),
            ] {
                m.agent
                    .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                        preview: preview.into(),
                        markdown: preview.into(),
                        is_code: language.is_some(),
                        code_language: language.map(str::to_owned),
                        comment: comment.into(),
                        ..Default::default()
                    })));
            }
        });
        let last = model.read(cx).agent.render_snapshot().staged_quotes[5].id;
        view.update(cx, |v, cx| {
            v.remove_staged_quotes(
                AgentIntent::RemoveQuote {
                    id: last,
                    comment: None,
                },
                w,
                cx,
            );
        });
        w.refresh();
    });
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    (view, win)
}

fn tray_controls(view: &Entity<AgentSurface>, win: &mut VisualTestContext, fit: &Fit) -> Vec<(String, Bounds<Pixels>)> {
    let mut found: Vec<(String, Bounds<Pixels>)> = Vec::new();
    loop {
        let viewport = win.debug_bounds("staged-material").unwrap();
        let shown: Vec<_> = view.read_with(win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .filter(|(id, bounds, _)| inside(*bounds, viewport) || id == "staged-quotes-undo")
                .map(|(id, bounds, _)| (id.clone(), *bounds))
                .collect()
        });
        assert_apart(&format!("tray at {}", fit.at), &shown);
        for (id, bounds) in shown {
            if !found.iter().any(|(seen, _)| *seen == id) {
                found.push((id, bounds));
            }
        }
        let before = view.read_with(win, |v, _| v.quote_tray_scroll().offset().y);
        wheel_at(win, viewport.center(), -40.);
        if view.read_with(win, |v, _| v.quote_tray_scroll().offset().y) == before {
            return found;
        }
    }
}

fn check_tray(view: &Entity<AgentSurface>, win: &mut VisualTestContext, fit: &Fit) {
    let at = &fit.at;
    let (quotes, documents) = view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        (
            snap.staged_quotes.iter().map(|q| q.id).collect::<Vec<_>>(),
            snap.staged_documents.iter().map(|d| d.id).collect::<Vec<_>>(),
        )
    });
    assert_eq!((quotes.len(), documents.len()), (5, 2), "{at}");
    let folded = view.read_with(win, |v, cx| super::super::tray_height(0., false, v.palette(cx)));
    assert_eq!(folded, 4. * (fit.holds(48.) + 2.), "{at}");

    let surround = win.debug_bounds("composer-surround").unwrap();
    assert!(inside(surround, fit.window), "{at}: {surround:?}");
    assert!(inside(win.debug_bounds("staged-material").unwrap(), surround), "{at}");
    let nodes = Nodes::shown(win);
    let notice = nodes.named(Role::Status, "Skipped one folder");
    assert_eq!(notice.size.height, px(fit.holds(24.).max(26.)), "{at}");
    let effort = nodes.named(Role::Label, "high");
    assert_eq!(effort.size.height, px(fit.text(15.)), "{at}");
    let model = win.debug_bounds("staged-delegate-model").unwrap();
    assert_eq!(model.size.height, px(fit.text(16.)), "{at}");
    let tile = win.debug_bounds("staged-quote-tile").unwrap();
    assert_eq!(tile.size, size(px(fit.holds(40.)), px(fit.holds(40.))), "{at}");

    let controls = tray_controls(view, win, fit);
    let control = |id: &str| {
        controls
            .iter()
            .find(|(seen, _)| seen == id)
            .unwrap_or_else(|| panic!("{id} at {at}: {controls:?}"))
            .1
    };
    let icon = |id: &str| assert_eq!(control(id).size, size(px(24.), px(24.)), "{id} at {at}");
    let mut whole = |id: &str, words: &str, designed: f32, padding: f32| {
        let bounds = control(id);
        let needed = shaped(view, win, words, fit.text(designed), FontWeight::SEMIBOLD) + padding;
        assert_eq!(bounds.size.height, px(fit.holds(26.) - 2.), "{id} at {at}");
        assert!(
            bounds.size.height >= crate::ui::text_sizes::line(px(fit.text(designed))) - px(2.),
            "{id} at {at}: {bounds:?}"
        );
        (bounds, needed)
    };
    for (id, words, padding) in [
        ("staged-quotes-clear", "Clear quotes", 12.),
        ("clear-attachments", "Clear files", 12.),
        ("staged-quotes-undo", "Undo", 16.),
    ] {
        let (bounds, needed) = whole(id, words, style::SMALL, padding);
        assert!(near(bounds.size.width, needed), "{id} at {at}: {bounds:?} for {needed}");
    }
    assert!(inside(control("staged-quotes-undo"), surround), "{at}");
    let (fold, needed) = whole("staged-quotes-fold", "Show 1 earlier", style::META, 12.);
    let clear = control("staged-quotes-clear");
    assert!(
        near(fold.size.width, needed) || (fold.size.width < px(needed) && near(clear.left() - fold.right(), 2.)),
        "{at}: {fold:?} for {needed} beside {clear:?}"
    );
    let words = win.debug_bounds("staged-quotes-fold-words").unwrap();
    assert!(
        words.left() + px(0.5) >= fold.left() && words.right() <= fold.right() + px(0.5),
        "{at}: {words:?} outside {fold:?}"
    );
    icon("dismiss-attachment-notice");
    icon("remove-staged-delegate");
    let holding = |quoted: f32, comment: f32| {
        px(fit
            .holds(48.)
            .max(quoted * fit.text(16.) + comment * fit.text(18.) + 8.)
            - 2.)
    };
    for (place, quote) in quotes.iter().enumerate().skip(1) {
        let row = control(&format!("staged-quote:{quote}")).size.height;
        if place == 2 {
            assert_eq!(row, holding(2., 2.), "{quote} at {at}");
        } else {
            assert!(
                [holding(1., 1.), holding(2., 1.)].contains(&row),
                "{quote} at {at}: {row:?}"
            );
        }
        icon(&format!("staged-quote-remove-{quote}"));
    }
    for document in &documents {
        let row = control(&format!("open-document:{document}"));
        assert_eq!(row.size.height, px(fit.holds(30.) - 2.), "{document} at {at}");
        assert!(
            row.size.height >= crate::ui::text_sizes::line(px(fit.text(style::SMALL))) - px(2.),
            "{document} at {at}: {row:?}"
        );
        icon(&format!("remove-document:{document}"));
    }
}

fn check_open_quote(view: &Entity<AgentSurface>, win: &mut VisualTestContext, fit: &Fit) {
    let at = &fit.at;
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let quote = v.model.read(cx).agent.render_snapshot().staged_quotes[3].clone();
            v.edit_staged_quote(&quote, w, cx);
        });
    });
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let card = win.debug_bounds("staged-quote-open").unwrap();
    let comment = win.debug_bounds("staged-quote-comment").unwrap();
    assert!(
        near(
            comment.top() - card.top(),
            8. + fit.holds(18.) + 8. + fit.text(18.) + 8.
        ),
        "{at}: {comment:?} in {card:?}"
    );
    assert!(
        comment.size.height >= px(fit.holds(36.)) && comment.size.height >= px(fit.text(22.) + 6. + 16.),
        "{at}: {comment:?}"
    );
    let mut choices = Vec::new();
    for (selector, words, weight, padding) in [
        ("staged-quote-open-remove", "Remove quote", FontWeight::MEDIUM, 20.),
        ("staged-quote-open-cancel", "Cancel", FontWeight::MEDIUM, 20.),
        ("staged-quote-open-save", "Save", FontWeight::SEMIBOLD, 28.),
    ] {
        let button = win.debug_bounds(selector).unwrap();
        let needed = shaped(view, win, words, fit.text(style::SMALL), weight) + padding;
        assert_eq!(button.size.height, px(fit.holds(style::CONTROL)), "{words} at {at}");
        assert!(
            near(button.size.width, needed),
            "{words} at {at}: {button:?} for {needed}"
        );
        assert!(
            near(button.top() - comment.bottom(), 8.) && near(card.bottom() - button.bottom(), 8.),
            "{words} at {at}: {button:?} under {comment:?} in {card:?}"
        );
        choices.push((words.to_owned(), button));
    }
    assert_apart(&format!("open quote at {at}"), &choices);
    win.update(|w, cx| view.update(cx, |v, cx| v.cancel_quote_popover(w, cx)));
    win.run_until_parked();
}

fn select_last_answer(view: &Entity<AgentSurface>, win: &mut VisualTestContext, from_end: Option<usize>) {
    use crate::drawer::selection::{SelectionPoint, ThreadSelection};

    win.update(|_, cx| {
        view.update(cx, |v, cx| {
            let segment = v.quotes.last_frame.borrow().scope_segments("md-3")[0].clone();
            let end = segment.display_text.len();
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: from_end.map_or(0, |letters| end - letters),
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint { offset: end, ..anchor },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            cx.notify();
        });
    });
    win.run_until_parked();
}

fn check_selection_actions(view: &Entity<AgentSurface>, win: &mut VisualTestContext, fit: &Fit) {
    let at = &fit.at;
    select_last_answer(view, win, Some(4));
    let pill = win.debug_bounds("selection-pill").unwrap();
    assert!(inside(pill, fit.window), "{at}: {pill:?}");
    let actions: Vec<_> = Nodes::shown(win)
        .0
        .into_iter()
        .filter(|(role, _, bounds)| *role == Role::Button && inside(*bounds, pill))
        .map(|(_, name, bounds)| (name, bounds))
        .collect();
    assert!(actions.len() >= 2, "{at}: {actions:?}");
    assert_apart(&format!("selection actions at {at}"), &actions);
    let action = fit.holds(26.);
    let mut lines: Vec<Pixels> = actions.iter().map(|(_, bounds)| bounds.top()).collect();
    lines.dedup();
    for (name, bounds) in &actions {
        assert_eq!(bounds.size.height, px(action), "{name} at {at}");
    }
    assert!(
        near(pill.size.height, 8. + lines.len() as f32 * (action + 2.) - 2.),
        "{at}: {pill:?} for {} lines of {action}",
        lines.len()
    );
}

struct Popover {
    dialog: Bounds<Pixels>,
    field: Bounds<Pixels>,
    cancel: Bounds<Pixels>,
    confirm: Bounds<Pixels>,
}

impl Popover {
    fn shown(win: &mut VisualTestContext, fit: &Fit) -> Self {
        let at = &fit.at;
        let nodes = Nodes::shown(win);
        let popover = Self {
            dialog: nodes.named(Role::Dialog, "Quote"),
            field: nodes.named(Role::MultilineTextInput, "Quote comment"),
            cancel: win.debug_bounds("quote-card-cancel").unwrap(),
            confirm: win.debug_bounds("quote-card-confirm").unwrap(),
        };
        let Self {
            dialog,
            field,
            cancel,
            confirm,
        } = popover;
        let close = nodes.named(Role::Button, "Close quote");
        let hint = win.debug_bounds("quote-card-hint").unwrap();
        assert!(
            inside(dialog, fit.window) && dialog.bottom() <= fit.window.bottom() - px(7.5),
            "{at}: {dialog:?} in {:?}",
            fit.window
        );
        let parts = [
            ("close".to_owned(), close),
            ("comment".to_owned(), field),
            ("hint".to_owned(), hint),
            ("cancel".to_owned(), cancel),
            ("confirm".to_owned(), confirm),
        ];
        assert_apart(&format!("quote popover at {at}"), &parts);
        for (name, bounds) in &parts {
            assert!(inside(*bounds, dialog), "{name} at {at}: {bounds:?} outside {dialog:?}");
        }
        let roomy = fit.window.bottom() - dialog.top() - px(8.) >= px(fit.holds(288.));
        let (quoted, padding) = if roomy { (4., 7.) } else { (2., 4.) };
        let title = fit.holds(24.);
        assert!(
            near(close.center().y - dialog.top(), 13. + title / 2.),
            "{at}: {close:?} in {dialog:?}"
        );
        assert!(
            near(
                field.top() - dialog.top(),
                13. + title + 10. + 12. + quoted * fit.text(18.) + 10. + padding + 1.
            ),
            "{at}: {field:?} in {dialog:?}"
        );
        let lines = f32::from(field.size.height - px(6.)) / fit.text(22.);
        assert!(
            lines >= 1. && lines.fract() == 0.,
            "{at}: {field:?} holds {lines} lines"
        );
        for button in [cancel, confirm] {
            assert_eq!(button.size.height, px(fit.holds(style::CONTROL)), "{at}");
            assert!(
                button.top() + px(0.5) >= field.bottom() + px(padding + 11.)
                    && button.bottom() <= dialog.bottom() - px(12.5),
                "{at}: {button:?} under {field:?} in {dialog:?}"
            );
        }
        let hint_lines = f32::from(hint.size.height) / fit.text(14.);
        assert!(
            (1. ..=2.).contains(&hint_lines) && hint_lines.fract() == 0.,
            "{at}: {hint:?} holds {hint_lines} lines"
        );
        let actions = fit.holds(style::CONTROL).max(2. * fit.text(14.));
        assert!(
            near(dialog.bottom() - field.bottom(), padding + 1. + 10. + actions + 13.),
            "{at}: {dialog:?} ends {:?} under {field:?} for actions {actions} tall",
            dialog.bottom() - field.bottom()
        );
        popover
    }
}

fn check_popover(view: &Entity<AgentSurface>, win: &mut VisualTestContext, fit: &Fit) {
    let at = &fit.at;
    select_last_answer(view, win, None);
    win.update(|w, cx| view.update(cx, |v, cx| assert!(v.open_quote_popover_from_selection(w, cx))));
    win.run_until_parked();
    let Popover {
        dialog,
        field,
        cancel,
        confirm,
    } = Popover::shown(win, fit);
    assert_eq!(field.size.height, px(fit.text(22.) + 6.), "{at}");
    let title = win.debug_bounds("quote-card-title").unwrap();
    let needed = shaped(view, win, "Quote", fit.text(style::UI), FontWeight::SEMIBOLD);
    assert!(
        near(title.size.width, needed) && inside(title, dialog),
        "{at}: {title:?} for {needed} in {dialog:?}"
    );
    for (button, words, weight, inset) in [
        (cancel, "Cancel", FontWeight::MEDIUM, 20.),
        (confirm, "Add", FontWeight::SEMIBOLD, 24.),
    ] {
        let needed = shaped(view, win, words, fit.text(style::SMALL), weight) + inset;
        assert!(
            near(button.size.width, needed),
            "{words} at {at}: {button:?} for {needed}"
        );
    }
    if fit.window.size.height >= px(TALL) {
        let quoted = view.read_with(win, |v, _| {
            v.quotes
                .last_frame
                .borrow()
                .selection_bounds(v.quotes.selection.as_ref().unwrap())
                .unwrap()
        });
        assert!(
            dialog.bottom() <= quoted.top() + px(0.5) || dialog.top() + px(0.5) >= quoted.bottom(),
            "{at}: {dialog:?} over {quoted:?}"
        );
    }

    win.update(|_, cx| {
        view.read(cx).quote_comment_entity().update(cx, |comment, cx| {
            comment.set_text("Ask the pilot about the bar.\n".repeat(11), cx);
        });
    });
    for height in [f32::from(fit.window.size.height), 700., 640., 600., 560., 480.] {
        let fit = fit.resized(height);
        win.simulate_resize(fit.window.size);
        win.run_until_parked();
        Popover::shown(win, &fit);
        let tray = win.debug_bounds("staged-material").unwrap();
        assert!(
            tray.size.height <= px(height - fit.holds(232.)),
            "{}: {tray:?} leaves less than the rest of the drawer needs",
            fit.at
        );
    }
}

#[gpui::test]
fn staged_material_and_the_quote_popover_follow_the_text_size_and_keep_their_rows_in_a_cramped_drawer(
    cx: &mut TestAppContext,
) {
    for stop in [11, 13, 20] {
        for (width, height) in [(WIDTH, TALL), (360., TALL), (360., 480.)] {
            let fit = Fit::new(stop, width, height);
            let (view, win) = staged(cx, stop, (width, height));
            check_tray(&view, win, &fit);
            check_open_quote(&view, win, &fit);
            check_selection_actions(&view, win, &fit);
            check_popover(&view, win, &fit);
        }
    }
}

#[test]
fn command_lookup_an_empty_standalone_command_search_offers_send() {
    let nodes = check_command_hints("/zzzzzz", &["Enter send", "Esc close"], &["↑↓ move", "Enter pick"]);
    nodes.named(
        Role::Label,
        "No command by that name. Enter sends it to the Agent as it is.",
    );
}

#[test]
fn command_lookup_a_nested_search_offers_arrows_but_never_send() {
    check_command_hints(
        "/side ask about /mo",
        &["↑↓ move", "Tab pick", "Esc close"],
        &["Enter send"],
    );
}

#[test]
fn command_lookup_an_empty_nested_search_does_not_promise_to_send_the_draft() {
    let nodes = check_command_hints(
        "/side ask about /zzzzzz",
        &["Esc close"],
        &["Enter send", "↑↓ move", "Tab pick"],
    );
    nodes.named(Role::Label, "No command by that name.");
}

fn check_command_hints(draft: &str, expected: &[&str], absent: &[&str]) -> Nodes {
    let (mut cx, model) = super::large_text_drawer(super::child_drawer);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(360.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input(draft);
    win.run_until_parked();
    let nodes = Nodes::shown(win);
    for &key in expected {
        let (_, hint, bounds) = nodes
            .0
            .iter()
            .find(|(role, text, _)| *role == Role::Label && text.split("  ").any(|part| part == key))
            .unwrap_or_else(|| panic!("{draft} missing {key}"));
        assert_hint_fits(&view, win, hint, *bounds);
    }
    for &key in absent {
        assert!(
            !nodes
                .0
                .iter()
                .any(|(role, text, _)| *role == Role::Label && text.contains(key)),
            "{draft} {key}"
        );
    }
    nodes
}
