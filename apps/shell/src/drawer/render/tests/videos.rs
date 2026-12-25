use super::{
    click_drawer_control, focus_button,
    projects::control_bounds,
    viewed_images::{Drawer, encoded, open, png},
};
use crate::{
    agent::{
        AgentEvent, AgentIntent, ThreadAction,
        types::{AgentCommand, ImageLaunch},
        wire::parse_agent_event,
    },
    drawer::selection::{SelectionGranularity, SelectionPoint, ThreadSelection, video_still},
};
use crowbar_protocol::lever::{GeneratedImageLaunchStatus, MAX_VIDEO_STILL_PNG_BYTES, VIDEO_STILL_MAX_EDGE};
use gpui::{Role, TestAppContext, px};
use serde_json::{Value, json};
use std::time::Instant;

const EMBED: &str = "![Demo](/a/demo.webm)";
const REPLY: &str = "Here it is.\n\n![Demo](/a/demo.webm)\n\nIt runs for 12 seconds.";
const PLAY: &str = "Play demo.webm in Viewer";
const OPEN: &str = "Open in Viewer, demo.webm";

fn video(still: Option<&str>) -> Value {
    let mut video = json!({"id":"video-1","at":REPLY.find(EMBED),"name":"demo.webm"});
    if let Some(still) = still {
        video["still"] = json!({"width":640,"height":360,"png_base64":still});
    }
    video
}

fn turn(videos: &[Value]) -> Value {
    json!({"turn":1,"state":"done","ended":2,"message":"Record it","answer":REPLY,"videos":videos})
}

fn picture() -> String {
    encoded(&png(640, 360))
}

fn attempt(drawer: &Drawer<'_>) -> Option<Instant> {
    drawer.asked.try_iter().find_map(|command| match command {
        AgentCommand::OpenVideo { request, started } => {
            assert_eq!((request.thread.as_str(), request.id.as_str()), ("thread", "video-1"));
            Some(started)
        }
        _ => None,
    })
}

fn result(started: Instant, status: GeneratedImageLaunchStatus) -> AgentEvent {
    AgentEvent::VideoLaunch {
        thread: "thread".into(),
        id: "video-1".into(),
        started,
        status,
    }
}

#[test]
fn a_still_decodes_only_within_what_lever_keeps() {
    let decodes = |bytes: &[u8]| video_still(&encoded(bytes)).is_some();
    let edge = VIDEO_STILL_MAX_EDGE;
    assert!(decodes(&png(edge, edge)));
    assert!(!decodes(&png(edge + 1, 1)));
    assert!(!decodes(&png(1, edge + 1)));
    assert!(!decodes(b"not a picture"));
    let mut heavy = png(1, 1);
    heavy.resize(MAX_VIDEO_STILL_PNG_BYTES + 1, 0);
    assert!(!decodes(&heavy));
}

#[gpui::test]
fn a_video_opens_by_pointer_and_keyboard_and_a_failure_is_explained_beside_it(cx: &mut TestAppContext) {
    for (width, still, label) in [
        (360., Some(picture()), PLAY),
        (360., None, OPEN),
        (1024., Some(picture()), PLAY),
        (1024., None, OPEN),
    ] {
        let mut drawer = open(cx, width, &turn(&[video(still.as_deref())]));
        assert!(drawer.has(Role::Button, label), "{width}");
        let bounds = control_bounds(&drawer.view, drawer.win, "video:video-1").unwrap();
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.size.height >= px(24.),
            "{width} {bounds:?}"
        );
        assert_eq!(focus_button(drawer.win, label), 3, "{width}");
        drawer.keys("enter");
        let first = attempt(&drawer).unwrap();
        assert!(drawer.has(Role::Status, "Opening…"));
        assert_eq!(drawer.keys("enter").as_deref(), Some(label));
        assert!(attempt(&drawer).is_none(), "one attempt at a time");
        for (status, said) in [
            (
                GeneratedImageLaunchStatus::Missing,
                Some("The video was moved or deleted."),
            ),
            (
                GeneratedImageLaunchStatus::Changed,
                Some("The video has changed. It wasn’t opened."),
            ),
            (
                GeneratedImageLaunchStatus::Unavailable,
                Some("Couldn’t open the video. Try again."),
            ),
            (GeneratedImageLaunchStatus::Opened, None),
        ] {
            let started = match status {
                GeneratedImageLaunchStatus::Missing => first,
                GeneratedImageLaunchStatus::Changed => {
                    drawer.keys("space");
                    attempt(&drawer).unwrap()
                }
                _ => {
                    click_drawer_control(&drawer.view, drawer.win, "video:video-1");
                    attempt(&drawer).unwrap()
                }
            };
            drawer.event(result(started, status));
            assert!(!drawer.has(Role::Status, "Opening…"));
            if let Some(said) = said {
                assert!(drawer.has(Role::Status, said), "{said}");
            }
        }
        let after = drawer.model.read_with(drawer.win, |m, _| {
            assert!(m.agent.state().error().is_none());
            assert_eq!(m.agent.current_draft(), "");
            m.agent.state().turns()[0].videos[0].launch
        });
        assert_eq!(after, ImageLaunch::Ready);
    }
}

#[gpui::test]
fn a_still_has_its_size_before_and_without_a_picture_and_never_moves_the_keyboard(cx: &mut TestAppContext) {
    let size = |drawer: &mut Drawer<'_>| control_bounds(&drawer.view, drawer.win, "video:video-1").unwrap().size;
    let mut broken = open(cx, 360., &turn(&[video(Some("bm90IGEgcGljdHVyZQ=="))]));
    assert!(broken.has(Role::Button, PLAY));
    let expected = size(&mut broken);
    let mut drawer = open(cx, 360., &turn(&[]));
    assert!(!drawer.has(Role::Button, PLAY) && !drawer.has(Role::Button, OPEN));
    let event = |still: Option<&str>| {
        parse_agent_event(&json!({"event":"video","thread":"thread","turn":1,"video":video(still)})).unwrap()
    };
    drawer.event(event(None));
    focus_button(drawer.win, OPEN);
    drawer.event(event(Some(&picture())));
    assert_eq!(drawer.focused().as_deref(), Some(PLAY));
    assert_eq!(size(&mut drawer), expected);
}

#[gpui::test]
fn an_unfinished_embed_a_link_and_a_remote_video_stay_as_the_reply_wrote_them(cx: &mut TestAppContext) {
    for answer in [
        "Here it is.\n\n![Demo](/a/demo.we",
        "Here it is.\n\n[Demo](/a/demo.webm)",
        "Here it is.\n\n![Demo](https://example.org/demo.webm)",
        "Here it is.\n\n```\n![Demo](/a/demo.webm)\n```",
    ] {
        let turn = json!({"turn":1,"state":"working","message":"Record it","answer":answer,
            "videos":[video(Some(&picture()))]});
        let mut drawer = open(cx, 360., &turn);
        assert!(!drawer.has(Role::Button, PLAY), "{answer}");
    }
}

#[gpui::test]
fn words_selected_across_a_video_copy_its_embed_as_written(cx: &mut TestAppContext) {
    let drawer = open(cx, 360., &turn(&[video(Some(&picture()))]));
    let point = |segment, offset| SelectionPoint { segment, offset };
    let selection = ThreadSelection {
        scope: "md-1".into(),
        anchor: point(0, 0),
        head: point(2, "It runs for 12 seconds.".len()),
        granularity: SelectionGranularity::Char,
        anchor_word: 0..0,
        anchor_snippet: None,
        tail_snippet: None,
    };
    drawer.view.read_with(drawer.win, |v, cx| {
        let frame = v.quote_selection().last_frame.borrow();
        let copied = frame.extract(&selection).unwrap();
        assert_eq!((copied.plain.as_str(), copied.markdown.as_str()), (REPLY, REPLY));
        let quoted = frame.quote(&selection, v.model.read(cx).agent.state()).unwrap();
        assert_eq!(quoted.extracted.markdown, REPLY);
    });
}

#[gpui::test]
fn a_subagents_video_shows_in_its_pane_and_not_in_the_thread(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Record it","answer":"Done.","subagents":[
        {"subagent":"helper","title":"Helper","state":"done","acts":[
            {"act":"record","kind":"command","title":"record","state":"done","at":REPLY.len()}],
         "messages":[{"role":"prompt","text":REPLY},{"role":"answer","text":REPLY,"videos":[video(Some(&picture()))]},
            {"role":"note","text":"Finished."}]}]});
    for width in [360., 1024.] {
        let mut drawer = open(cx, width, &turn);
        assert!(!drawer.has(Role::Button, PLAY), "{width}");
        drawer.view.update_in(drawer.win, |v, w, cx| {
            v.action(ThreadAction::Subagent("helper".into()), w, cx);
        });
        drawer.win.run_until_parked();
        assert!(drawer.has(Role::Button, PLAY), "{width}");
        click_drawer_control(&drawer.view, drawer.win, "video:video-1");
        drawer.event(result(attempt(&drawer).unwrap(), GeneratedImageLaunchStatus::Missing));
        assert!(drawer.has(Role::Status, "The video was moved or deleted."), "{width}");
    }
}

#[gpui::test]
fn a_parents_video_shows_beside_its_child_and_opens_from_the_parent(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 1024., &turn(&[]));
    let link = json!({"access":"files-only","thread":"thread","turn":1,"group":"check","task":"test"});
    let threads = json!({"event":"threads","threads":[{"thread":"thread","title":"Demo"},
        {"thread":"child","title":"Review","parent":link}]});
    drawer.event(parse_agent_event(&threads).unwrap());
    drawer.model.update(drawer.win, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
    });
    for event in [
        json!({"reply":"resumed","thread":"child","parent":link,
            "turns":[{"turn":1,"message":"Review","state":"done","answer":"Fine."}]}),
        json!({"reply":"task-parent","thread":"child","parent":{"thread":"thread","turns":[turn(&[video(None)])]}}),
        json!({"event":"video","thread":"thread","turn":1,"video":video(Some(&picture()))}),
    ] {
        drawer.event(parse_agent_event(&event).unwrap());
    }
    drawer.view.update(drawer.win, |_, cx| cx.notify());
    drawer.win.run_until_parked();
    assert!(drawer.has(Role::Button, PLAY));
    click_drawer_control(&drawer.view, drawer.win, "video:video-1");
    drawer.event(result(attempt(&drawer).unwrap(), GeneratedImageLaunchStatus::Changed));
    drawer.view.update(drawer.win, |_, cx| cx.notify());
    drawer.win.run_until_parked();
    assert!(drawer.has(Role::Status, "The video has changed. It wasn’t opened."));
}
