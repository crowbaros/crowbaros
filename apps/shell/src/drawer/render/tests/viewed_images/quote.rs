use super::{
    super::{press_and_hold, projects::control_bounds, projects::show_tip},
    *,
};
use crate::agent::{
    AgentRenderSnapshot, StagedImage,
    controller::{QuoteAt, QuoteInput, QuoteTarget},
};

const TEXT_ONLY: &str = "The message box here takes text only.";
const LOADING: &str = "Wait for the picture to load.";

fn staged_picture(name: &str) -> StagedImage {
    StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some(name.into()),
        data_base64: encoded(&png(4, 4)).into(),
        source_path: None,
    }
}

fn picture_quote(at: QuoteAt, name: &str) -> AgentIntent {
    AgentIntent::AddQuote(Box::new(QuoteInput {
        at,
        images: vec![staged_picture(name)],
        ..QuoteInput::default()
    }))
}

impl Drawer<'_> {
    fn draft(&mut self) -> AgentRenderSnapshot {
        self.model.read_with(self.win, |m, _| m.agent.render_snapshot())
    }

    fn intend(&mut self, intent: AgentIntent) {
        self.view.update_in(self.win, |v, w, cx| {
            v.dispatch_intent(intent, w, cx);
        });
        self.win.run_until_parked();
    }

    fn in_message_box(&mut self) -> bool {
        self.win
            .update(|w, cx| self.view.read(cx).input.focus_handle(cx).is_focused(w))
    }

    /// The Quote button's description and whether it is off.
    fn quote_button(&mut self) -> Option<(Option<String>, bool)> {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Quote"))
            .map(|(_, node)| (node.description().map(str::to_owned), node.is_disabled()))
    }

    fn refused(&mut self, reason: &str) {
        assert_eq!(self.quote_button(), Some((Some(reason.to_owned()), true)));
        let before = self.draft().staged_quotes;
        for key in ["enter", "space"] {
            self.focus_quote();
            self.win.simulate_keystrokes(key);
            self.win.run_until_parked();
        }
        click_drawer_control(&self.view, self.win, "lightbox-quote");
        assert!(self.view.read_with(self.win, |v, _| v.has_lightbox()), "{reason}");
        assert_eq!(self.draft().staged_quotes, before, "{reason}");
        assert!(
            self.has(Role::Status, reason) || reason == LOADING,
            "{reason} is on screen"
        );
    }

    fn focus_quote(&mut self) {
        for _ in 0..6 {
            if self.focused().as_deref() == Some("Quote") {
                return;
            }
            self.keys("tab");
        }
        panic!("Tab reaches Quote");
    }

    fn sent(&self) -> bool {
        self.asked
            .try_iter()
            .any(|command| matches!(command, AgentCommand::Send { .. }))
    }
}

#[gpui::test]
fn one_press_puts_the_picture_in_front_in_the_message_box_and_goes_there(cx: &mut TestAppContext) {
    for (width, key) in [(360., Some("enter")), (1024., Some("space")), (360., None)] {
        let mut drawer = open(cx, width, &three());
        drawer.win.simulate_input("Compare");
        click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
        drawer.keys("right");
        drawer.answer("viewed-b", kept(320, 200), true);
        assert_eq!(drawer.quote_button(), Some((None, false)));
        match key {
            Some(key) => {
                drawer.focus_quote();
                press_and_hold(drawer.win, key);
            }
            None => click_drawer_control(&drawer.view, drawer.win, "lightbox-quote"),
        }
        drawer.win.run_until_parked();

        assert!(drawer.view.read_with(drawer.win, |v, _| !v.has_lightbox()));
        assert!(drawer.in_message_box(), "{width}");
        let draft = drawer.draft();
        let [quote] = draft.staged_quotes.as_slice() else {
            panic!("one quote: {:?}", draft.staged_quotes);
        };
        assert_eq!(
            (quote.preview.as_str(), quote.markdown.as_str(), quote.comment.as_str()),
            ("", "", "")
        );
        let source = quote.source.as_ref().unwrap();
        assert_eq!(source.card_label(), "one.png");
        assert_eq!(source.markdown_header().as_deref(), Some("From one.png:"));
        assert!(source.file_path.is_none());
        let [picture] = quote.images.as_slice() else {
            panic!("one picture")
        };
        assert_eq!((picture.width, picture.height), (320, 200));
        assert_eq!(picture.mime_type, "image/png");
        assert_eq!(*picture.data_base64, *encoded(&png(320, 200)));
        assert_eq!(picture.label.as_deref(), Some("one.png"));
        assert!(picture.source_path.is_none());
        assert!(!drawer.sent(), "nothing is sent");
        assert_eq!(draft.draft, "Compare");
    }
}

#[gpui::test]
fn a_quoted_picture_takes_a_comment_and_can_be_removed(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.answer("viewed-a", kept(320, 200), false);
    click_drawer_control(&drawer.view, drawer.win, "lightbox-quote");
    let id = drawer.draft().staged_quotes[0].id;
    click_drawer_control(&drawer.view, drawer.win, &format!("staged-quote:{id}"));
    drawer.win.simulate_input("Move the footer down");
    assert!(drawer.keys("enter").is_some());
    assert_eq!(drawer.draft().staged_quotes[0].comment, "Move the footer down");
    focus_button(drawer.win, "Remove quote 1");
    drawer.keys("enter");
    assert!(drawer.draft().staged_quotes.is_empty());
}

#[gpui::test]
fn a_comment_being_written_is_kept_when_a_picture_is_quoted(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 1024., &three());
    drawer.intend(picture_quote(QuoteAt::Current, "first.png"));
    let first = drawer.draft().staged_quotes[0].id;
    click_drawer_control(&drawer.view, drawer.win, &format!("staged-quote:{first}"));
    drawer.win.simulate_input("Half a thought");
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.answer("viewed-a", kept(320, 200), false);
    click_drawer_control(&drawer.view, drawer.win, "lightbox-quote");
    let quotes = drawer.draft().staged_quotes;
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes[0].comment, "Half a thought");
    assert_eq!(quotes[1].comment, "");
    assert!(drawer.view.read_with(drawer.win, |v, _| !v.has_quote_popover()));
    assert!(drawer.in_message_box());
}

#[gpui::test]
fn a_full_message_stays_as_it_is_and_the_view_says_why(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    drawer.win.simulate_input("Compare");
    for at in 0..4 {
        drawer.intend(picture_quote(QuoteAt::Current, &format!("quoted-{at}.png")));
    }
    drawer.intend(AgentIntent::StageAttachments {
        target_key: "thread".into(),
        images: vec![staged_picture("attached.png")],
        documents: Vec::new(),
        notice: None,
    });
    let press = |drawer: &mut Drawer<'_>| {
        click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
        drawer.answer("viewed-a", kept(320, 200), true);
        drawer.focus_quote();
        drawer.keys("enter")
    };
    press(&mut drawer);
    assert!(drawer.in_message_box(), "the sixth image fits");

    let before = drawer.draft();
    assert_eq!(before.staged_quotes.len() + before.staged_images.len(), 6);
    assert_eq!(press(&mut drawer).as_deref(), Some("Quote"));
    let notice = "Image limit reached (6). Skipped “one.png”.";
    assert!(drawer.has(Role::Status, notice));
    assert_eq!(drawer.quote_button(), Some((None, false)));
    let after = drawer.draft();
    assert_eq!(after.staged_quotes, before.staged_quotes);
    assert_eq!(after.staged_images, before.staged_images);
    assert_eq!(after.draft, before.draft);
    assert_eq!(after.attachment_notice, before.attachment_notice);
    assert!(!drawer.sent());

    drawer
        .view
        .update_in(drawer.win, |v, _, cx| v.open_lightbox_original(cx));
    drawer.focus_quote();
    drawer.keys("enter");
    assert!(drawer.has(Role::Status, notice));
    let started = drawer
        .asked
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::OpenViewedImage { started, .. } => Some(started),
            _ => None,
        })
        .unwrap();
    drawer.event(AgentEvent::ViewedImageLaunch {
        thread: "thread".into(),
        id: "viewed-a".into(),
        started,
        status: GeneratedImageLaunchStatus::Missing,
    });
    assert!(drawer.has(Role::Status, "The original image was moved or deleted."));

    drawer.focus_quote();
    drawer.keys("enter");
    assert!(drawer.has(Role::Status, notice));
    drawer.keys("right");
    assert!(!drawer.has(Role::Status, notice), "it was about the picture before");

    for at in [QuoteAt::Current, QuoteAt::Chosen(QuoteTarget::Thread("thread".into()))] {
        let staged = drawer.draft().staged_quotes.len();
        drawer.intend(picture_quote(at, "elsewhere.png"));
        assert_eq!(
            drawer.draft().staged_quotes.len(),
            staged + 1,
            "other ways to quote do not count"
        );
    }
}

#[gpui::test]
fn quote_waits_for_the_larger_picture_and_says_when_there_is_none(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.refused(LOADING);
    drawer.answer("viewed-a", ViewedImageCopy::Removed, true);
    drawer.refused(REMOVED);
    drawer.keys("right");
    drawer.answer("viewed-b", ViewedImageCopy::Unavailable, false);
    drawer.refused(FAILED);
    let bounds = control_bounds(&drawer.view, drawer.win, "lightbox-quote").unwrap();
    drawer
        .win
        .simulate_mouse_move(bounds.center(), None, Modifiers::default());
    show_tip(drawer.win);
    let tip = drawer
        .win
        .debug_bounds("Tip: Quote\nCouldn’t load the larger picture.")
        .unwrap();
    assert!(tip.left() >= px(0.) && tip.right() <= px(360.), "{tip:?}");
    drawer.keys("right");
    assert_eq!(drawer.quote_button(), Some((Some(LOADING.into()), true)));
    drawer.keys("left");
    drawer.answer("viewed-b", kept(320, 200), false);
    assert_eq!(drawer.quote_button(), Some((None, false)));
}

#[gpui::test]
fn a_sent_picture_can_be_quoted_and_a_waiting_one_has_no_button(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.",
        "images":[{"id":"first","mime_type":"image/png","width":320,"height":200,"label":"first.png",
            "thumbnail_base64":encoded(&png(64, 40))}]});
    let mut drawer = open(cx, 360., &turn);
    let images = drawer
        .model
        .read_with(drawer.win, |m, _| m.agent.state().turns()[0].images.clone());
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.open_lightbox_attachments("thread", &images, 0, w, cx);
    });
    drawer.win.run_until_parked();
    drawer.refused(LOADING);
    drawer.event(AgentEvent::Attachment {
        id: "first".into(),
        mime_type: "image/png".into(),
        width: 320,
        height: 200,
        data_base64: encoded(&png(320, 200)),
    });
    drawer.focus_quote();
    drawer.keys("enter");
    let staged = drawer.draft().staged_quotes;
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].source.as_ref().unwrap().card_label(), "first.png");
    assert_eq!(*staged[0].images[0].data_base64, *encoded(&png(320, 200)));

    let waiting = staged[0].images.clone();
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.open_lightbox_staged_list(&waiting, 0, w, cx);
    });
    drawer.win.run_until_parked();
    assert_eq!(drawer.larger(), LargerPicture::Shown);
    assert_eq!(drawer.quote_button(), None);
    assert_eq!(drawer.keys("tab").as_deref(), Some("Close"));
    drawer.view.update_in(drawer.win, AgentSurface::quote_lightbox);
    assert_eq!(drawer.draft().staged_quotes.len(), 1);
}

#[gpui::test]
fn a_subagents_picture_goes_to_the_message_box_in_reach_of_its_pane(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","subagents":[
        {"subagent":"helper","title":"Helper","state":"done",
         "acts":[look(1, "viewed-a", Some("one.png"))],"messages":[{"role":"answer","text":"Fine."}]}]});
    for (width, stays) in [(360., false), (1024., true)] {
        let mut drawer = open(cx, width, &turn);
        drawer.view.update_in(drawer.win, |v, w, cx| {
            v.action(ThreadAction::Subagent("helper".into()), w, cx);
        });
        drawer.win.run_until_parked();
        click_drawer_control(&drawer.view, drawer.win, "viewed:1-helper:act-1:viewed-a");
        drawer.answer("viewed-a", kept(320, 200), true);
        drawer.focus_quote();
        drawer.keys("enter");
        assert!(drawer.in_message_box(), "{width}");
        drawer.win.simulate_input("Fix it");
        let draft = drawer.draft();
        assert_eq!(draft.staged_quotes.len(), 1);
        assert_eq!(draft.draft, "Fix it");
        let open = drawer
            .model
            .read_with(drawer.win, |m, _| m.agent.open_subagent_showing().is_some());
        assert_eq!(open, stays, "{width}");
        assert_eq!(!drawer.thumbnails().is_empty(), stays, "{width}");
    }
}

#[gpui::test]
fn a_refused_subagents_picture_leaves_its_pane_open(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","subagents":[
        {"subagent":"helper","title":"Helper","state":"done",
         "acts":[look(1, "viewed-a", Some("one.png"))],"messages":[{"role":"answer","text":"Fine."}]}]});
    let mut drawer = open(cx, 360., &turn);
    for at in 0..6 {
        drawer.intend(picture_quote(QuoteAt::Current, &format!("quoted-{at}.png")));
    }
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.action(ThreadAction::Subagent("helper".into()), w, cx);
    });
    drawer.win.run_until_parked();
    click_drawer_control(&drawer.view, drawer.win, "viewed:1-helper:act-1:viewed-a");
    drawer.answer("viewed-a", kept(320, 200), true);
    click_drawer_control(&drawer.view, drawer.win, "lightbox-quote");
    assert_eq!(drawer.draft().staged_quotes.len(), 6);
    assert!(drawer.view.read_with(drawer.win, |v, _| v.has_lightbox()));
    assert_eq!(
        drawer.keys("escape").as_deref(),
        Some("View full size, one.png, 1 of 1")
    );
}

#[gpui::test]
fn the_keyboard_stays_with_a_comment_that_could_not_be_saved(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","subagents":[
        {"subagent":"helper","title":"Helper","state":"done",
         "acts":[look(1, "viewed-a", Some("one.png"))],"messages":[{"role":"answer","text":"Fine."}]}]});
    let mut drawer = open(cx, 360., &turn);
    drawer.intend(picture_quote(QuoteAt::Current, "first.png"));
    let first = drawer.draft().staged_quotes[0].id;
    click_drawer_control(&drawer.view, drawer.win, &format!("staged-quote:{first}"));
    let comment = drawer.view.read_with(drawer.win, |v, _| v.quote_comment_entity());
    comment.update(drawer.win, |field, cx| {
        field.receive_comment_paste(gpui::Task::ready(None), cx);
    });
    drawer.win.run_until_parked();
    drawer.view.update_in(drawer.win, |v, w, cx| {
        v.action(ThreadAction::Subagent("helper".into()), w, cx);
    });
    drawer.win.run_until_parked();
    click_drawer_control(&drawer.view, drawer.win, "viewed:1-helper:act-1:viewed-a");
    drawer.answer("viewed-a", kept(320, 200), true);
    click_drawer_control(&drawer.view, drawer.win, "lightbox-quote");
    assert_eq!(drawer.draft().staged_quotes.len(), 2);
    assert!(drawer.view.read_with(drawer.win, |v, _| v.has_quote_popover()));
    let view = drawer.view.clone();
    assert!(drawer.win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
}

#[gpui::test]
fn a_question_steps_aside_for_a_quoted_picture(cx: &mut TestAppContext) {
    for owner in [None, Some("helper")] {
        let turn = json!({"turn":1,"state":"working","message":"Look",
            "acts":[look(1, "viewed-a", Some("one.png"))],
            "subagents":[{"subagent":"helper","title":"Helper","state":"working",
                "acts":[look(2, "viewed-b", Some("two.png"))],"messages":[]}],
            "requests":[{"request":"ask","kind":"question","state":"waiting","subagent":owner,
                "questions":[{"id":"day","prompt":"Which day?","options":[{"id":"today","label":"Today"}]}]}]});
        let mut drawer = open(cx, 360., &turn);
        if owner.is_some() {
            drawer.view.update_in(drawer.win, |v, w, cx| {
                v.action(ThreadAction::Subagent("helper".into()), w, cx);
            });
            drawer.win.run_until_parked();
        }
        let (tile, id) = match owner {
            Some(_) => ("viewed:1-helper:act-2:viewed-b", "viewed-b"),
            None => ("viewed:1:act-1:viewed-a", "viewed-a"),
        };
        click_drawer_control(&drawer.view, drawer.win, tile);
        drawer.answer(id, kept(320, 200), true);
        click_drawer_control(&drawer.view, drawer.win, "lightbox-quote");
        assert_eq!(drawer.draft().staged_quotes.len(), 1, "{owner:?}");
        assert!(drawer.in_message_box(), "{owner:?}");
        drawer.win.simulate_input("Fix it");
        let draft = drawer.draft();
        assert_eq!(draft.draft, "Fix it", "{owner:?}");
        let id = draft.staged_quotes[0].id;
        assert!(
            control_bounds(&drawer.view, drawer.win, &format!("staged-quote:{id}")).is_some(),
            "{owner:?}"
        );
    }
}

#[gpui::test]
fn a_child_in_front_of_its_parent_takes_no_pictures_and_says_so(cx: &mut TestAppContext) {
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
    click_drawer_control(&drawer.view, drawer.win, "viewed:parent-1:act-1:viewed-p");
    assert!(drawer.has(Role::Status, "Loading full resolution…"));
    drawer.refused(TEXT_ONLY);
    drawer.answer("viewed-p", ViewedImageCopy::Removed, false);
    drawer.refused(TEXT_ONLY);
    drawer.keys("escape");
    click_drawer_control(&drawer.view, drawer.win, "viewed:parent-1:act-1:viewed-p");
    drawer.answer("viewed-p", kept(320, 200), false);
    assert!(
        !drawer.has(Role::Status, TEXT_ONLY),
        "looking at a picture needs no warning"
    );
    drawer.refused(TEXT_ONLY);
    let quoted = drawer.model.read_with(drawer.win, |m, _| m.agent.total_staged_quotes());
    assert_eq!(quoted, 0);
}

#[gpui::test]
fn quote_sits_beside_close_and_the_row_fits_the_narrowest_drawer(cx: &mut TestAppContext) {
    let acts: Vec<Value> = (0..16)
        .map(|at| {
            look(
                at,
                &format!("viewed-{at}"),
                Some("display-arrangement-with-three-monitors-and-scale.png"),
            )
        })
        .collect();
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"Done.","acts":acts});
    for width in [360., 1024.] {
        let mut drawer = open(cx, width, &turn);
        click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-9:viewed-9");
        drawer.answer("viewed-9", kept(320, 200), true);
        let places: Vec<_> = [
            "lightbox-viewer",
            "lightbox-prev",
            "lightbox-next",
            "lightbox-quote",
            "lightbox-close",
        ]
        .into_iter()
        .map(|id| control_bounds(&drawer.view, drawer.win, id).unwrap())
        .collect();
        for (at, place) in places.iter().enumerate() {
            assert!(place.size.width >= px(24.) && place.size.height >= px(24.));
            assert!(
                place.left() >= px(0.) && place.right() <= px(width),
                "{width} {place:?}"
            );
            assert!(at == 0 || place.left() >= places[at - 1].right(), "{width} {places:?}");
            assert_eq!(place.top(), places[0].top());
        }
        assert!(places[4].left() - places[3].right() <= px(10.));
        let round = ["Open in Viewer", "Previous image", "Next image", "Quote", "Close"];
        for name in round.iter().chain(&round) {
            assert_eq!(drawer.keys("tab").as_deref(), Some(*name), "{width}");
        }
        for name in round.iter().rev().skip(1) {
            assert_eq!(drawer.keys("shift-tab").as_deref(), Some(*name), "{width}");
        }
    }
}

#[gpui::test]
fn a_held_enter_neither_quotes_twice_nor_sends(cx: &mut TestAppContext) {
    let mut drawer = open(cx, 360., &three());
    click_drawer_control(&drawer.view, drawer.win, "viewed:1:act-1:viewed-a");
    drawer.answer("viewed-a", kept(320, 200), false);
    drawer.focus_quote();
    press_and_hold(drawer.win, "enter");
    assert_eq!(drawer.draft().staged_quotes.len(), 1);
    assert!(!drawer.sent());
}
