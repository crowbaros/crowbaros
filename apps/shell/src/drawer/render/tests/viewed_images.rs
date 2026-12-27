mod quote;

use super::{click_drawer_control, drawer_test_model, focus_button, projects::has};
use crate::{
    agent::{
        AgentEvent, AgentIntent, CommandSender, ThreadAction, connected_controller,
        types::{AgentCommand, ImageLaunch},
        wire::parse_agent_event,
    },
    drawer::{
        AgentSurface, handle_agent_event,
        lightbox::LargerPicture,
        selection::{viewed_copy, viewed_thumbnail},
    },
    model::Model,
};
use base64::Engine as _;
use crowbar_protocol::lever::{
    GeneratedImageLaunchStatus, MAX_VIEWED_COPY_PNG_BYTES, MAX_VIEWED_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE,
    VIEWED_COPY_MAX_EDGE, ViewedImageCopy, ViewedImageReply,
};
use gpui::{Entity, Focusable, Modifiers, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::sync::mpsc::Receiver;

const FAILED: &str = "Couldn’t load the larger picture.";
const REMOVED: &str = "The larger picture is no longer kept.";

pub(super) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(width, height, image::Rgba([40, 90, 140, 255]))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

pub(super) fn encoded(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn look(act: usize, picture: &str, name: Option<&str>) -> Value {
    json!({"act":format!("act-{act}"),"kind":"read","title":"one.png","state":"done","at":0,"order":act,
        "viewed_images":[{"id":picture,"name":name,"width":640,"height":400,"thumbnail_base64":encoded(&png(240, 150))}]})
}

pub(super) struct Drawer<'a> {
    pub(super) model: Entity<Model>,
    pub(super) view: Entity<AgentSurface>,
    pub(super) win: &'a mut VisualTestContext,
    pub(super) asked: Receiver<AgentCommand>,
}

pub(super) fn open<'a>(cx: &'a mut TestAppContext, width: f32, turn: &Value) -> Drawer<'a> {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = drawer_test_model(cx);
    let (sender, asked) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent_tx = Some(sender);
        m.agent = connected_controller();
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        let threads = json!({"event":"threads","threads":[
            {"thread":"thread","title":"Captures"},{"thread":"other","title":"Other"}]});
        m.agent.handle_event(parse_agent_event(&threads).unwrap());
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("thread".into())));
        let resumed = json!({"reply":"resumed","thread":"thread","title":"Captures","turns":[turn]});
        m.agent.handle_event(parse_agent_event(&resumed).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    win.simulate_resize(size(px(width), px(920.)));
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    Drawer {
        model,
        view,
        win,
        asked,
    }
}

impl Drawer<'_> {
    pub(super) fn focused(&mut self) -> Option<String> {
        self.win.update(gpui::Window::simulate_next_frame);
        self.win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        tree.nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .and_then(|(_, node)| node.label().map(str::to_owned))
    }

    pub(super) fn keys(&mut self, keys: &str) -> Option<String> {
        self.win.simulate_keystrokes(keys);
        self.win.run_until_parked();
        self.focused()
    }

    pub(super) fn event(&mut self, event: AgentEvent) {
        let model = self.model.clone();
        TestAppContext::update(self.win, |cx| handle_agent_event(&model, event, cx));
        self.win.run_until_parked();
    }

    fn answer(&mut self, id: &str, copy: ViewedImageCopy, original: bool) {
        self.event(AgentEvent::ViewedImage(ViewedImageReply {
            thread: "thread".into(),
            id: id.into(),
            copy,
            original,
        }));
    }

    fn asked(&self) -> Vec<String> {
        self.asked
            .try_iter()
            .filter_map(|command| match command {
                AgentCommand::ReadViewedImage(request) => {
                    assert_eq!(request.thread, "thread");
                    Some(request.id)
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn has(&mut self, role: Role, name: &str) -> bool {
        has(self.win, role, name)
    }

    fn larger(&mut self) -> LargerPicture {
        self.view
            .read_with(self.win, |v, _| v.lightbox().unwrap().larger.clone())
    }

    fn thumbnails(&mut self) -> Vec<String> {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .filter_map(|(_, node)| node.label())
            .filter(|label| label.starts_with("View full size"))
            .map(str::to_owned)
            .collect()
    }
}

fn kept(width: u32, height: u32) -> ViewedImageCopy {
    ViewedImageCopy::Kept {
        width,
        height,
        data_base64: encoded(&png(width, height)),
    }
}

fn three() -> Value {
    json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"They match.","acts":[
        look(1, "viewed-a", Some("one.png")), look(2, "viewed-b", Some("one.png")),
        look(3, "viewed-a", Some("one.png")), look(4, "viewed-c", None)]})
}

const TILES: [&str; 3] = [
    "View full size, one.png, 1 of 3",
    "View full size, one.png, 2 of 3",
    "View full size, Image, 3 of 3",
];

#[test]
fn viewed_pictures_decode_only_within_what_lever_keeps() {
    let thumbnail = |bytes: &[u8]| viewed_thumbnail(&encoded(bytes), None).is_some();
    let edge = THUMBNAIL_MAX_EDGE;
    assert!(thumbnail(&png(edge, edge)));
    assert!(viewed_thumbnail(&encoded(&png(edge, 40)), Some(1.4)).is_some());
    assert!(!thumbnail(&png(edge + 1, 1)));
    assert!(!thumbnail(b"not a picture"));
    let mut heavy = png(1, 1);
    heavy.resize(MAX_VIEWED_THUMBNAIL_PNG_BYTES + 1, 0);
    assert!(!thumbnail(&heavy));
    assert!(viewed_copy(&encoded(&png(VIEWED_COPY_MAX_EDGE, 2))).is_some());
    assert!(viewed_copy(&encoded(&png(2, VIEWED_COPY_MAX_EDGE + 1))).is_none());
    heavy.resize(MAX_VIEWED_COPY_PNG_BYTES + 1, 0);
    assert!(viewed_copy(&encoded(&heavy)).is_none());
}

#[gpui::test]
fn a_run_shows_its_pictures_once_each_folded_and_open_in_rows_that_fit(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let mut drawer = open(cx, width, &three());
        assert_eq!(drawer.thumbnails(), TILES, "{width}");
        let bounds = drawer.view.read_with(drawer.win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .filter(|(id, _, _)| id.starts_with("viewed:"))
                .map(|(_, bounds, _)| *bounds)
                .collect::<Vec<_>>()
        });
        assert_eq!(bounds.len(), 3);
        assert!(
            bounds
                .iter()
                .all(|b| b.top() == bounds[0].top() && b.right() <= px(width)),
            "{width} {bounds:?}"
        );
        click_drawer_control(&drawer.view, drawer.win, "burst:act-1");
        assert!(drawer.view.read_with(drawer.win, |v, cx| {
            v.model
                .read(cx)
                .agent
                .render_snapshot()
                .expanded_bursts
                .contains("burst:act-1")
        }));
        assert_eq!(drawer.thumbnails(), TILES);
    }
}

#[gpui::test]
fn pictures_show_while_the_agent_works_and_a_broken_thumbnail_keeps_its_place(cx: &mut TestAppContext) {
    let mut broken = look(1, "viewed-a", Some("one.png"));
    broken["viewed_images"][0]["thumbnail_base64"] = json!("");
    let turn = json!({"turn":1,"state":"working","message":"Look","acts":[broken,
        {"act":"now","kind":"command","title":"cargo test","state":"working","at":0,"order":9}]});
    let mut drawer = open(cx, 360., &turn);
    assert_eq!(drawer.thumbnails(), ["View full size, one.png, 1 of 1"]);
    let shown = |drawer: &mut Drawer<'_>| {
        drawer.view.read_with(drawer.win, |v, cx| {
            let acts = &v.model.read(cx).agent.state().turns()[0].acts;
            v.viewed_thumbnail("thread", &acts[0].viewed_images[0], None).is_some()
        })
    };
    assert!(!shown(&mut drawer));
    let mut again = look(1, "viewed-a", Some("one.png"));
    again["event"] = json!("act");
    again["thread"] = json!("thread");
    again["turn"] = json!(1);
    drawer.event(parse_agent_event(&again).unwrap());
    assert!(shown(&mut drawer), "a thumbnail that came later shows");
}

#[gpui::test]
fn captures_of_the_agents_own_windows_show_under_the_folded_run_live_and_resumed(cx: &mut TestAppContext) {
    let audit = json!({"kind":"window","target":"0x7","title":"Build","app_id":"foot","width":640,"height":400,
        "scale":120,"mime":"image/png","bytes":900,"truncated":false,"timestamp":1});
    let act = |at: usize, kind: &str, title: &str, detail: Option<String>, picture: &str| {
        let mut act = look(at, picture, None);
        act["kind"] = json!(kind);
        act["title"] = json!(title);
        act["detail"] = json!(detail);
        act
    };
    let acts = [
        act(
            1,
            "other",
            "crowbar_capture_window",
            Some(audit.to_string()),
            "viewed-a",
        ),
        act(2, "input", "Clicked Build (30, 40)", None, "viewed-b"),
        act(3, "input", "Typed in Build", Some("cargo test".into()), "viewed-c"),
    ];
    let tiles = [1, 2, 3].map(|at| format!("View full size, Image, {at} of 3"));
    let bare = acts.clone().map(|mut act| {
        act.as_object_mut().unwrap().remove("viewed_images");
        act
    });

    let mut live = open(
        cx,
        360.,
        &json!({"turn":1,"state":"working","message":"Check it","acts":bare}),
    );
    assert!(live.thumbnails().is_empty());
    for mut act in acts.clone() {
        act["event"] = json!("act");
        act["thread"] = json!("thread");
        act["turn"] = json!(1);
        live.event(parse_agent_event(&act).unwrap());
    }
    assert_eq!(live.thumbnails(), tiles);

    let mut resumed = open(
        cx,
        360.,
        &json!({"turn":1,"state":"done","ended":2,"message":"Check it","answer":"It works.","acts":acts}),
    );
    assert_eq!(resumed.thumbnails(), tiles);
    let folded = resumed.view.read_with(resumed.win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().expanded_bursts.is_empty()
    });
    assert!(folded);
}

#[gpui::test]
fn the_keyboard_opens_steps_through_and_leaves_the_full_size_view(cx: &mut TestAppContext) {
    for width in [360., 1024.] {
        let mut drawer = open(cx, width, &three());
        focus_button(drawer.win, TILES[1]);
        assert_eq!(drawer.keys("enter").as_deref(), Some("one.png, 2 of 3"));
        assert_eq!(drawer.asked(), ["viewed-b"]);
        assert!(drawer.has(Role::Dialog, "one.png, 2 of 3"));
        assert!(drawer.has(Role::Status, "2 of 3"));
        assert!(drawer.has(Role::Status, "Loading full resolution…"));
        assert!(!drawer.has(Role::Button, "Open in Viewer"));

        drawer.answer("viewed-a", kept(320, 200), true);
        drawer.event(AgentEvent::ViewedImage(ViewedImageReply {
            thread: "other".into(),
            id: "viewed-b".into(),
            copy: ViewedImageCopy::Removed,
            original: true,
        }));
        drawer.event(AgentEvent::Error {
            code: "harness-failed".into(),
            message: "Something else".into(),
            request: None,
        });
        assert_eq!(
            drawer.larger(),
            LargerPicture::Loading,
            "another answer changes nothing"
        );
        drawer.answer("viewed-b", kept(320, 200), true);
        assert_eq!(drawer.larger(), LargerPicture::Shown);
        assert!(drawer.view.read_with(drawer.win, |v, _| {
            let view = v.lightbox().unwrap();
            view.image.is_some() && view.data_base64.is_some()
        }));

        let round = ["Open in Viewer", "Previous image", "Next image", "Quote", "Close"];
        for name in round.iter().chain(&round) {
            assert_eq!(drawer.keys("tab").as_deref(), Some(*name), "{width}");
        }
        for name in round.iter().rev().skip(1) {
            assert_eq!(drawer.keys("shift-tab").as_deref(), Some(*name), "{width}");
        }
        for control in [
            "lightbox-viewer",
            "lightbox-prev",
            "lightbox-next",
            "lightbox-quote",
            "lightbox-close",
        ] {
            let bounds = super::projects::control_bounds(&drawer.view, drawer.win, control).unwrap();
            assert!(
                bounds.right() <= px(width) && bounds.size.width >= px(24.),
                "{control} {bounds:?}"
            );
        }

        assert_eq!(drawer.keys("right").as_deref(), Some("Image, 3 of 3"));
        assert_eq!(drawer.keys("right").as_deref(), Some("Image, 3 of 3"));
        assert_eq!(drawer.asked(), ["viewed-c"]);
        for name in ["Previous image", "Quote", "Close"] {
            assert_eq!(drawer.keys("tab").as_deref(), Some(name), "{width}");
        }
        drawer.keys("shift-tab");
        assert_eq!(drawer.keys("shift-tab").as_deref(), Some("Previous image"));
        drawer.keys("enter");
        assert!(drawer.has(Role::Status, "2 of 3"));
        assert_eq!(
            drawer.keys("space").as_deref(),
            Some("Next image"),
            "the first picture has none before it"
        );
        assert!(drawer.has(Role::Status, "1 of 3"));
        drawer.keys("left");
        assert_eq!(drawer.asked(), ["viewed-b", "viewed-a"]);

        assert_eq!(drawer.keys("escape").as_deref(), Some(TILES[1]));
        assert!(drawer.view.read_with(drawer.win, |v, _| !v.has_lightbox()));
        assert_eq!(drawer.keys("space").as_deref(), Some("one.png, 2 of 3"));
        drawer.keys("shift-tab");
        assert_eq!(drawer.keys("enter").as_deref(), Some(TILES[1]));
    }
}

#[gpui::test]
fn a_pointer_opens_a_thumbnail_and_closing_leaves_the_keyboard_on_it(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-4:viewed-c");
    assert_eq!(drawer.focused().as_deref(), Some("Image, 3 of 3"));
    drawer
        .win
        .simulate_click(gpui::point(px(4.), px(4.)), Modifiers::default());
    assert_eq!(drawer.focused().as_deref(), Some(TILES[2]));
    drawer.win.simulate_input("words");
    drawer.model.read_with(drawer.win, |m, _| {
        assert_eq!(m.agent.current_draft(), "");
    });
}

#[gpui::test]
fn a_removed_copy_keeps_the_thumbnail_and_a_failed_read_can_be_tried_again(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.answer("viewed-a", ViewedImageCopy::Removed, true);
    assert!(drawer.has(Role::Status, REMOVED));
    assert!(drawer.has(Role::Button, "Open in Viewer"));
    assert!(!drawer.has(Role::Button, "Try again"));
    assert!(
        drawer
            .view
            .read_with(drawer.win, |v, _| v.lightbox().unwrap().image.is_none())
    );

    drawer.keys("right");
    drawer.answer("viewed-b", ViewedImageCopy::Unavailable, false);
    assert!(drawer.has(Role::Status, FAILED));
    assert!(!drawer.has(Role::Button, "Open in Viewer"));
    drawer.asked();
    assert_eq!(drawer.keys("shift-tab").as_deref(), Some("Try again"));
    assert_eq!(
        drawer.keys("enter").as_deref(),
        Some("one.png, 2 of 3"),
        "the keyboard stays in the view"
    );
    assert_eq!(drawer.asked(), ["viewed-b"]);
    let broken = ViewedImageCopy::Kept {
        width: 4,
        height: 4,
        data_base64: "bm90IGEgcGljdHVyZQ==".into(),
    };
    drawer.answer("viewed-b", broken, false);
    assert_eq!(drawer.larger(), LargerPicture::Failed(FAILED.into()));
    assert!(
        drawer
            .model
            .read_with(drawer.win, |m, _| m.agent.state().error().is_none())
    );
}

#[gpui::test]
fn the_original_opens_in_viewer_and_a_changed_one_is_explained_in_the_view(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.answer("viewed-a", kept(64, 40), true);
    let started = |drawer: &Drawer<'_>| {
        drawer.asked.try_iter().find_map(|command| match command {
            AgentCommand::OpenViewedImage { request, started } => {
                assert_eq!((request.thread.as_str(), request.id.as_str()), ("thread", "viewed-a"));
                Some(started)
            }
            _ => None,
        })
    };
    assert_eq!(drawer.keys("tab").as_deref(), Some("Open in Viewer"));
    drawer.keys("enter");
    let first = started(&drawer).unwrap();
    drawer.keys("enter");
    assert!(started(&drawer).is_none(), "one attempt at a time");
    let result = |started, status| AgentEvent::ViewedImageLaunch {
        thread: "thread".into(),
        id: "viewed-a".into(),
        started,
        status,
    };
    drawer.event(result(first, GeneratedImageLaunchStatus::Changed));
    assert!(drawer.has(Role::Status, "The original image has changed. It wasn’t opened."));
    drawer.keys("enter");
    let second = started(&drawer).unwrap();
    drawer.event(result(first, GeneratedImageLaunchStatus::Missing));
    let launch = |drawer: &mut Drawer<'_>| drawer.view.read_with(drawer.win, |v, _| v.lightbox().unwrap().launch);
    assert_eq!(launch(&mut drawer), ImageLaunch::Opening(second));
    drawer.event(result(second, GeneratedImageLaunchStatus::Opened));
    assert_eq!(launch(&mut drawer), ImageLaunch::Ready);
}

#[gpui::test]
fn the_view_keeps_the_keyboard_until_the_thread_changes(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    let focus = crate::agent::AgentEffect::Focus(crate::agent::FocusTarget::Composer);
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.apply_effects(vec![focus], Some(w), cx);
    });
    assert_eq!(drawer.focused().as_deref(), Some("one.png, 1 of 3"));
    let model = drawer.model.clone();
    model.update(drawer.win, |m, cx| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("other".into())));
        cx.notify();
    });
    drawer.view.update(drawer.win, |_, cx| cx.notify());
    drawer.win.run_until_parked();
    drawer.win.update(|w, cx| {
        let v = drawer.view.read(cx);
        assert!(!v.has_lightbox());
        assert!(v.input.focus_handle(cx).is_focused(w) || v.focus.is_focused(w));
    });
}

#[gpui::test]
fn a_subagents_pictures_show_in_its_pane_after_each_run_and_not_in_the_thread(cx: &mut TestAppContext) {
    let mut acts = vec![
        look(1, "viewed-a", Some("one.png")),
        look(2, "viewed-a", Some("one.png")),
        look(3, "viewed-b", Some("two.png")),
    ];
    acts[2]["at"] = json!(6);
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","subagents":[
        {"subagent":"helper","title":"Helper","state":"done","acts":acts,
         "messages":[{"role":"answer","text":"First."},{"role":"answer","text":"Last."}]}]});
    for width in [360., 1024.] {
        let mut drawer = open(cx, width, &turn);
        assert!(drawer.thumbnails().is_empty(), "{width}");
        drawer.view.update_in(drawer.win, |v, w, cx| {
            v.action(ThreadAction::Subagent("helper".into()), w, cx);
        });
        drawer.win.run_until_parked();
        let shown = ["View full size, one.png, 1 of 1", "View full size, two.png, 1 of 1"];
        assert_eq!(drawer.thumbnails(), shown, "{width}");
        click_drawer_control(&drawer.view, drawer.win, "viewed:1-helper:act-3:viewed-b");
        assert_eq!(drawer.asked(), ["viewed-b"]);
        assert_eq!(drawer.keys("escape").as_deref(), Some(shown[1]), "{width}");
    }
}

#[gpui::test]
fn a_sent_picture_uses_the_same_controls_and_ends_its_wait_with_an_error(cx: &mut TestAppContext) {
    let picture = |id: &str| {
        json!({"id":id,"mime_type":"image/png","width":320,"height":200,"label":format!("{id}.png"),
            "thumbnail_base64":encoded(&png(64, 40))})
    };
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.",
        "images":[picture("first"),picture("second")]});
    let mut drawer = open(cx, 360., &turn);
    let images = drawer
        .model
        .read_with(drawer.win, |m, _| m.agent.state().turns()[0].images.clone());
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.open_lightbox_attachments("thread", &images, 0, w, cx);
    });
    assert_eq!(drawer.focused().as_deref(), Some("first.png, 1 of 2"));
    drawer.event(AgentEvent::Attachment {
        id: "first".into(),
        mime_type: "image/png".into(),
        width: 320,
        height: 200,
        data_base64: encoded(&png(320, 200)),
    });
    assert_eq!(drawer.larger(), LargerPicture::Shown);
    assert_eq!(drawer.keys("tab").as_deref(), Some("Next image"));
    drawer.keys("enter");
    drawer.event(AgentEvent::Error {
        code: "invalid-request".into(),
        message: "The picture is gone.".into(),
        request: None,
    });
    assert_eq!(drawer.larger(), LargerPicture::Failed("The picture is gone.".into()));
    drawer.keys("escape");
    drawer
        .win
        .update(|w, cx| assert!(drawer.view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn a_parents_pictures_show_beside_its_child_and_are_read_from_the_parent(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 1024., &three());
    let mut turn = three();
    turn["acts"] = json!([look(1, "viewed-p", Some("parent.png"))]);
    let link = json!({"access":"files-only","thread":"thread","turn":1,"group":"check","task":"test"});
    for event in [
        json!({"event":"threads","threads":[{"thread":"thread","title":"Captures"},
            {"thread":"child","title":"Review","parent":link}]}),
        json!({"reply":"resumed","thread":"child","parent":link,
            "turns":[{"turn":1,"message":"Review","state":"done","answer":"Fine."}]}),
        json!({"reply":"task-parent","thread":"child","parent":{"thread":"thread","turns":[turn]}}),
    ] {
        if event["reply"] == "resumed" {
            drawer.model.update(drawer.win, |m, _| {
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
            });
        }
        drawer.event(parse_agent_event(&event).unwrap());
    }
    drawer.view.update(drawer.win, |_, cx| cx.notify());
    drawer.win.run_until_parked();
    assert_eq!(drawer.thumbnails(), ["View full size, parent.png, 1 of 1"]);
    drawer.asked();
    click_drawer_control(&drawer.view, drawer.win, "viewed:parent-1:act-1:viewed-p");
    assert_eq!(drawer.asked(), ["viewed-p"]);
}

#[gpui::test]
fn a_long_row_decodes_once_and_leaves_the_window_when_it_is_no_longer_shown(cx: &mut TestAppContext) {
    let count = 140;
    let acts: Vec<Value> = (0..count)
        .map(|at| look(at, &format!("viewed-{at}"), Some("one.png")))
        .collect();
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","acts":acts});
    let mut drawer = open(cx, 1024., &turn);
    let redraw = |drawer: &mut Drawer<'_>| {
        drawer.view.update(drawer.win, |_, cx| cx.notify());
        drawer.win.run_until_parked();
    };
    let images: Vec<_> = drawer.view.read_with(drawer.win, |v, _| {
        (0..count)
            .map(|at| {
                let key = format!("viewed-tile:thread:viewed-{at}");
                v.cached_preview(&key, || panic!("{key} was not kept")).unwrap()
            })
            .collect()
    });
    for _ in 0..3 {
        redraw(&mut drawer);
    }
    let left = |drawer: &mut Drawer<'_>| {
        drawer
            .win
            .update(|w, _| images.iter().filter(|image| w.has_image_atlas_entry(image)).count())
    };
    let drawn = left(&mut drawer);
    assert!(drawn > 0);
    drawer.view.read_with(drawer.win, |v, _| {
        for (at, image) in images.iter().enumerate() {
            let kept = v.cached_preview(&format!("viewed-tile:thread:viewed-{at}"), || None);
            assert!(std::sync::Arc::ptr_eq(&kept.unwrap(), image), "{at} was decoded again");
        }
    });
    drawer.model.update(drawer.win, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("other".into())));
    });
    for _ in 0..4 {
        redraw(&mut drawer);
    }
    assert_eq!(left(&mut drawer), drawn.min(128));
}

#[gpui::test]
fn an_embedded_picture_keeps_its_frame_and_opens_the_threads_copy(cx: &mut TestAppContext) {
    use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};

    let embed = "![Launch times](/a/one.png)";
    let pending = json!({"id":"media-1","at":0,"name":"one.png","picture":{"state":"pending"}});
    let preceding = look(1, "viewed-a", Some("one.png"));
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Show the chart","answer":embed,
        "acts":[preceding], "videos":[pending]});
    let mut ready = pending;
    ready["picture"] = preceding["viewed_images"][0].clone();
    ready["picture"]["state"] = json!("kept");
    let event = json!({"event":"video","thread":"thread","turn":1,"video":ready});
    let label = "View full size, Launch times";
    for (width, theme) in [
        (360., nullkeel_dark()),
        (360., nullkeel_light()),
        (1024., nullkeel_light()),
    ] {
        let mut drawer = open(cx, width, &turn);
        drawer.model.update(drawer.win, |m, _| {
            m.themes = Some(crate::theme_catalog::showing(&theme));
        });
        drawer.view.update(drawer.win, |_, cx| cx.notify());
        drawer.win.run_until_parked();
        let bounds = |drawer: &mut Drawer<'_>| {
            super::projects::control_bounds(&drawer.view, drawer.win, "picture:media-1").unwrap()
        };
        let reserved = bounds(&mut drawer);
        assert_eq!(drawer.thumbnails(), ["View full size, one.png, 1 of 1"]);
        assert!(reserved.left() >= px(0.) && reserved.right() <= px(width) && reserved.size.height > px(100.));
        drawer.event(parse_agent_event(&event).unwrap());
        assert_eq!(bounds(&mut drawer), reserved);
        assert_eq!(drawer.thumbnails(), [label]);
        focus_button(drawer.win, label);
        drawer.keys("enter");
        assert_eq!(drawer.asked(), ["viewed-a"]);
        drawer.answer("viewed-a", kept(640, 400), false);
        assert_eq!(drawer.larger(), LargerPicture::Shown);
        assert_eq!(drawer.keys("escape").as_deref(), Some(label));
        click_drawer_control(&drawer.view, drawer.win, "picture:media-1");
        assert_eq!(drawer.asked(), ["viewed-a"]);
    }
}

#[gpui::test]
fn only_the_kept_picture_moves_out_of_the_work_row_and_unreadable_and_web_pictures_are_links(cx: &mut TestAppContext) {
    let first = look(1, "viewed-a", Some("one.png"));
    let second = look(2, "viewed-b", Some("one.png"));
    let mut picture = first["viewed_images"][0].clone();
    picture["state"] = json!("kept");
    let answer = "![Broken](/a/bad.png)\n\n![Chart](/a/one.png)\n\n![Remote](https://example.org/remote.png)";
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Show the chart","answer":answer,
        "acts":[first, second], "videos":[
            {"id":"media-1","at":0,"name":"bad.png","picture":{"state":"unavailable"}},
            {"id":"media-2","at":answer.find("![Chart]"),"name":"one.png","picture":picture}]});
    let mut drawer = open(cx, 360., &turn);
    assert!(drawer.has(Role::Link, "Open Broken, /a/bad.png"));
    assert!(drawer.has(Role::Link, "Open Remote, example.org"));
    assert_eq!(
        drawer.thumbnails(),
        ["View full size, one.png, 1 of 1", "View full size, Chart"]
    );
    assert!(drawer.asked().is_empty());
}

#[gpui::test]
fn the_answer_stays_put_across_file_aliases_name_collisions_and_reencoded_reads(cx: &mut TestAppContext) {
    for (name, id, original, duplicate) in [
        ("one.png", "other", "different", false),
        ("alias.png", "viewed-a", "file", true),
        ("one.png", "reencoded", "file", true),
    ] {
        let mut read = look(1, "viewed-a", Some(name));
        read["viewed_images"][0]["original_id"] = json!("file");
        let turn = json!({"turn":1,"state":"done","ended":2,"message":"Compare","answer":"![Sample](/a/one.png)",
            "acts":[read], "videos":[{"id":"media-1","at":0,"name":"one.png","picture":{"state":"pending"}}]});
        let mut drawer = open(cx, 360., &turn);
        let bounds = |drawer: &mut Drawer<'_>| {
            super::projects::control_bounds(&drawer.view, drawer.win, "picture:media-1").unwrap()
        };
        let reserved = bounds(&mut drawer);
        assert_eq!(drawer.thumbnails().len(), 1);
        let mut result = look(2, id, Some("one.png"))["viewed_images"][0].clone();
        result["state"] = json!("kept");
        result["original_id"] = json!(original);
        let event = json!({"event":"video","thread":"thread","turn":1,
            "video":{"id":"media-1","at":0,"name":"one.png","picture":result}});
        drawer.event(parse_agent_event(&event).unwrap());
        assert_eq!(bounds(&mut drawer), reserved);
        assert_eq!(drawer.thumbnails().len(), if duplicate { 1 } else { 2 });
        assert!(drawer.has(Role::Button, "View full size, Sample"));
    }
}

#[gpui::test]
fn an_earlier_version_in_another_work_row_stays_in_place(cx: &mut TestAppContext) {
    let early = look(1, "earlier", Some("one.png"));
    let mut late = look(2, "later", Some("one.png"));
    let words = "The labels overlap.\n\n";
    late["at"] = json!(words.len());
    let answer = format!("{words}![Sample](/a/one.png)");
    let mut video = json!({"id":"media-1","at":words.len(),"name":"one.png","picture":{"state":"pending"}});
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Compare","answer":answer,
        "acts":[early,late],"videos":[video]});
    let mut drawer = open(cx, 360., &turn);
    let bounds =
        |drawer: &mut Drawer<'_>| super::projects::control_bounds(&drawer.view, drawer.win, "picture:media-1").unwrap();
    let reserved = bounds(&mut drawer);
    assert_eq!(drawer.thumbnails().len(), 2);
    video["picture"] = late["viewed_images"][0].clone();
    video["picture"]["state"] = json!("kept");
    let event = json!({"event":"video","thread":"thread","turn":1,"video":video});
    drawer.event(parse_agent_event(&event).unwrap());
    assert_eq!(bounds(&mut drawer), reserved);
    assert_eq!(
        drawer.thumbnails(),
        ["View full size, one.png, 1 of 1", "View full size, Sample"]
    );
}

#[gpui::test]
fn either_occurrence_can_identify_a_reencoded_work_picture_and_keep_focus(cx: &mut TestAppContext) {
    for at in [0, 1] {
        let mut acts = [
            look(1, "returned", Some("one.png")),
            look(2, "returned", Some("one.png")),
        ];
        acts[at]["viewed_images"][0]["original_id"] = json!("source");
        let mut video = json!({"id":"media-1","at":0,"name":"one.png","picture":{"state":"pending"}});
        let turn = json!({"turn":1,"state":"done","ended":2,"message":"Compare","answer":"![Sample](one.png)",
            "acts":acts,"videos":[video]});
        let mut drawer = open(cx, 360., &turn);
        focus_button(drawer.win, "View full size, one.png, 1 of 1");
        video["picture"] = look(3, "saved", Some("one.png"))["viewed_images"][0].clone();
        video["picture"]["state"] = json!("kept");
        video["picture"]["original_id"] = json!("source");
        let event = json!({"event":"video","thread":"thread","turn":1,"video":video});
        drawer.event(parse_agent_event(&event).unwrap());
        assert_eq!(drawer.thumbnails(), ["View full size, Sample"]);
        assert_eq!(drawer.focused().as_deref(), Some("Open one.png in the reply"));
        drawer.keys("enter");
        assert_eq!(drawer.asked(), ["saved"]);
    }
}
