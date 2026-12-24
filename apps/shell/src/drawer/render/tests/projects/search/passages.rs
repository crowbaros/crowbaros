use super::*;
use crate::agent::controller::BriefPlace;

const NEEDLE: &str = "blue heron";
const FILLER: &str = "Take the path around the lake, past the old wooden footbridge. ";

pub(super) fn visible(view: &Entity<AgentSurface>, win: &mut VisualTestContext, expected_scope: Option<&str>) {
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    view.read_with(win, |v, _| {
        let area = v.scroll.active.bounds();
        let frame = v.quotes.last_frame.borrow();
        let (line, at) = frame
            .segments
            .iter()
            .find_map(|s| s.display_text.find(NEEDLE).map(|at| (s, at)))
            .expect("the matching text is rendered");
        if let Some(scope) = expected_scope {
            assert!(line.scope.starts_with(scope), "{}", line.scope);
        }
        let rows = crate::drawer::selection::selection_rects(&line.layout, at..at + NEEDLE.len());
        assert!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|r| r.top() >= area.top() && r.bottom() <= area.bottom()),
            "{rows:?} in {area:?}"
        );
    });
}

fn visit(cx: &mut TestAppContext, state: &str, before: &str, after: &str, split: bool, cut: bool) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("end shift-left ctrl-k");
    win.simulate_input(NEEDLE);
    let answer = format!("{before}{EXCERPT}{after}");
    let at = answer.find(NEEDLE).unwrap();
    let mut hit = old();
    hit["link"]["position"] = json!({"offset":at,"text":NEEDLE});
    let start = at.saturating_sub(192);
    let end = answer.len().min(at + NEEDLE.len() + 512);
    let passage = json!({"offset":start,"text":&answer[start..end],"bytes":answer.len()});
    let page = results(query(&commands).request, &[hit]);
    deliver(&view, win, page);
    let title = selected(win);
    win.simulate_keystrokes("enter");
    let (request, link) = open(&commands);
    assert_eq!(
        link.point,
        Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Reply
        })
    );
    let mut data = turns(1, if state == "working" { 2 } else { 10 });
    let t = &mut data[1];
    t["state"] = json!(state);
    if state == "working" {
        t.as_object_mut().unwrap().remove("ended");
    }
    t["answer"] = json!(answer);
    if split {
        t["acts"] = json!([{"act":"act-read","kind":"read","title":"Read the notes","state":"done","at":EXCERPT.len(),"seq":1}]);
    }
    if cut {
        t["answer"] = json!(format!("{}…", &answer[..64 * 1024]));
        t["cut"] = json!([{"text":"answer","bytes":answer.len()}]);
        let mut reply = source(request);
        reply["passage"] = passage;
        deliver(&view, win, reply);
        let sent: Vec<_> = commands.try_iter().collect();
        assert!(
            sent.iter()
                .any(|cmd| matches!(cmd, AgentCommand::EarlierTurns { before: 97, .. }))
        );
        no_harness(&sent);
        data.extend(turns(11, 96));
        deliver(
            &view,
            win,
            json!({"reply":"turns","thread":"old","turns":data,"more":false}),
        );
    } else {
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":request,"passage":passage,"source":{
            "thread":"old","cwd":"/studio/Books","working":state=="working","turns":data}}),
        );
    }
    visible(&view, win, Some(if cut { "search-passage-2" } else { "md-2" }));
    assert_eq!(has(win, Role::Label, "Match in the saved reply"), cut);
    assert!(has(win, Role::Button, "Back to results"));
    assert_ne!(focused(win), "Find work or a command");
    no_harness(&commands.try_iter().collect::<Vec<_>>());
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(selected(win), title);
    assert_eq!(focused(win), "Find work or a command");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let input = &view.read(cx).input;
        assert!(input.focus_handle(cx).is_focused(w));
        assert_eq!(input.read(cx).text(), DRAFT);
        assert_eq!(input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
    });
}

#[gpui::test]
fn the_first_prose_before_a_tool_is_visible_instead_of_the_last_prose(cx: &mut TestAppContext) {
    visit(
        cx,
        "done",
        "",
        &format!("{}\n\nFinal answer.", FILLER.repeat(120)),
        true,
        false,
    );
}

#[gpui::test]
fn a_match_many_screens_down_the_same_paragraph_is_in_view(cx: &mut TestAppContext) {
    visit(cx, "done", &FILLER.repeat(90), &FILLER.repeat(40), false, false);
}

#[gpui::test]
fn a_match_after_a_long_plain_paragraph_opens_in_the_reply(cx: &mut TestAppContext) {
    let before = format!("{}\n\nSecond: ", FILLER.repeat(60).trim_end());
    visit(cx, "done", &before, "", false, false);
}

#[gpui::test]
fn a_match_in_an_incomplete_reply_is_in_view(cx: &mut TestAppContext) {
    for state in ["stopped", "failed", "interrupted", "working"] {
        visit(cx, state, &FILLER.repeat(90), &FILLER.repeat(40), false, false);
    }
}

#[gpui::test]
fn an_older_reply_with_its_only_match_past_the_text_cutoff_opens_at_that_passage(cx: &mut TestAppContext) {
    visit(cx, "done", &FILLER.repeat(2400), &FILLER.repeat(50), false, true);
}

#[gpui::test]
fn markdown_that_hides_the_literal_opens_at_a_labelled_slice_of_the_message(cx: &mut TestAppContext) {
    check_markdown_passage(cx, "Read the ", "**blue heron**");
}

#[gpui::test]
fn a_rendered_lookalike_before_the_literal_does_not_take_its_highlight(cx: &mut TestAppContext) {
    let before = format!("First: blue **heron**\n\n{}\n\nSecond: ", FILLER.repeat(90));
    check_markdown_passage(cx, &before, NEEDLE);
}

fn visit_brief(cx: &mut TestAppContext, brief: &str, literal: &str) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input(literal);
    let at = brief.find(literal).unwrap();
    let start = at.saturating_sub(12);
    let mut found = hit("old", "one", 1, &brief[start..], literal);
    found["link"]["point"]["message"] = json!("message");
    found["link"]["position"] = json!({"offset":at,"text":literal});
    deliver(&view, win, results(query(&commands).request, &[found]));
    win.simulate_keystrokes("enter");
    let (request, link) = open(&commands);
    assert_eq!(link.point.unwrap().message, ForkMessage::Message);
    let answer = FILLER.repeat(60);
    deliver(
        &view,
        win,
        json!({"reply":"history-source","request":request,"passage":{
            "text":&brief[start..],"offset":start,"bytes":brief.len()},
            "source":{"thread":"old","cwd":"/studio/Books",
                "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"files-only"},
                "turns":[{"turn":1,"message":brief,"state":"done","answer":answer}]}}),
    );
    let label = "Match in the saved message";
    if literal == NEEDLE {
        visible(&view, win, Some("assignment-1"));
        assert!(!has(win, Role::Label, label));
    } else {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert!(has(win, Role::Label, label));
        view.read_with(win, |v, _| {
            let area = v.scroll.active.bounds();
            let frame = v.quotes.last_frame.borrow();
            let place = |scope: &str| frame.scope_segments(scope)[0].bounds;
            let (brief, passage) = (place("assignment-1"), place("search-passage-1"));
            assert!(area.top() <= brief.top() && brief.bottom() < passage.top());
            assert!(passage.bottom() < place("md-1").top() && passage.bottom() <= area.bottom());
        });
    }
    view.update_in(win, |v, w, cx| {
        v.action(ThreadAction::Brief(BriefPlace::Turn(1)), w, cx);
    });
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        assert!(frame.scope_segments("assignment-1").is_empty());
        assert!(!frame.segments.iter().any(|s| s.display_text.contains(NEEDLE)));
    });
}

#[gpui::test]
fn a_match_in_a_brief_opens_the_brief_at_it(cx: &mut TestAppContext) {
    visit_brief(cx, &format!("Look for the {NEEDLE} by the lake."), NEEDLE);
    visit_brief(
        cx,
        &format!("{}\n\nLook for the {NEEDLE}.", FILLER.repeat(30).trim_end()),
        NEEDLE,
    );
}

#[gpui::test]
fn a_match_that_markdown_hides_in_a_brief_shows_right_under_it(cx: &mut TestAppContext) {
    visit_brief(cx, "Look for the **blue heron** by the lake.", "**blue heron**");
}

fn check_markdown_passage(cx: &mut TestAppContext, before: &str, literal: &str) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input(literal);
    let text = format!("{before}{literal} notes.");
    let start = before.len().saturating_sub(192);
    let passage = &text[start..];
    let mut hit = hit("old", "one", 2, &text[before.len().saturating_sub(12)..], literal);
    hit["link"]["position"] = json!({"offset":before.len(),"text":literal});
    deliver(&view, win, results(query(&commands).request, &[hit]));
    win.simulate_keystrokes("enter");
    let (request, _) = open(&commands);
    let mut data = turns(1, 8);
    data[1]["answer"] = json!(text);
    deliver(
        &view,
        win,
        json!({"reply":"history-source","request":request,"passage":{
        "text":passage,"offset":start,"bytes":text.len()},"source":{"thread":"old","turns":data}}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let label = crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Label && node.label() == Some("Match in the saved reply"))
        .and_then(|(_, node)| node.bounds())
        .expect("the saved passage label is on screen");
    view.read_with(win, |v, _| {
        let area = v.scroll.active.bounds();
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.segments.iter().find(|s| s.scope == "search-passage-2").unwrap();
        let prefix = if start == 0 { "" } else { "…" };
        assert_eq!(segment.display_text, format!("{prefix}{passage}"));
        let at = prefix.len() + before.len() - start;
        let rows = crate::drawer::selection::selection_rects(&segment.layout, at..at + literal.len());
        assert!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|r| r.top() >= area.top() && r.bottom() <= area.bottom()),
            "{rows:?} in {area:?} with passage {:?}",
            segment.bounds
        );
        let top = px((label.y0 / scale) as f32);
        assert!(
            top >= area.top() && top < segment.bounds.top() && segment.bounds.bottom() <= area.bottom(),
            "label at {top:?} with passage {:?} in {area:?}",
            segment.bounds
        );
    });
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(focused(win), "Find work or a command");
    assert!(selected(win).contains(literal));
}
