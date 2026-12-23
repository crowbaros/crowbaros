// SPDX-License-Identifier: MIT
mod interaction;
mod structured;

use super::{click_drawer_control, review_drawer};
use crate::{
    agent::{
        AgentIntent, ThreadAction, controller::compose_message_with_quotes, quote_place::QuotePlace,
        wire::parse_agent_event,
    },
    drawer::{
        AgentSurface,
        selection::{SelectionPoint, ThreadSelection},
    },
};
use crowbar_protocol::lever::{ForkMessage, ForkPoint};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::json;

pub(super) const THREAD: &str = "t-51c79fa368ab";
const ANSWER: &str =
    "Take the second option first. We could ship the first option or the second option and wait for the review.";
const HEADER: &str = "From thread \"Release plan\" (message: crowbar-thread://t-51c79fa368ab#turn-1-reply, \
                      text before: \" could ship the first option or \", text after: \" and wait for the review.\"):";

fn drawer(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    drawer_with(
        cx,
        json!([{"turn":1,"message":"Which option?","state":"done","answer":ANSWER}]),
    )
}

pub(super) fn drawer_with(
    cx: &mut TestAppContext,
    turns: serde_json::Value,
) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"parent","title":"Review the work"},
                {"thread":THREAD,"title":"Release plan","state":"done"},
                {"thread":"t-other","title":"Other plan","state":"done"}
            ]}))
            .unwrap(),
        );
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open(THREAD.into())));
        m.agent
            .handle_event(parse_agent_event(&json!({"reply":"resumed","thread":THREAD,"turns":turns})).unwrap());
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(800.)));
    win.run_until_parked();
    (view, win)
}

fn shown(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> String {
    view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .map(|s| s.display_text.replace('\u{a0}', " "))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn links(win: &mut VisualTestContext) -> Vec<String> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Link)
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect()
}

fn select_in(view: &Entity<AgentSurface>, win: &mut VisualTestContext, scope: &str, words: &str) {
    win.update(|_, cx| {
        view.update(cx, |v, _| {
            let segment = v
                .quotes
                .last_frame
                .borrow()
                .scope_segments(scope)
                .into_iter()
                .rfind(|segment| segment.display_text.contains(words))
                .unwrap()
                .clone();
            let start = segment.display_text.rfind(words).unwrap();
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor: SelectionPoint {
                    segment: segment.segment_ix,
                    offset: start + words.len(),
                },
                head: SelectionPoint {
                    segment: segment.segment_ix,
                    offset: start,
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
        });
    });
}

fn resume(view: &Entity<AgentSurface>, win: &mut VisualTestContext, turns: serde_json::Value) {
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&json!({"reply":"resumed","thread":THREAD,"turns":turns})).unwrap());
        });
        w.refresh();
    });
    win.run_until_parked();
}

#[gpui::test]
fn a_quote_from_a_reply_tells_the_agent_its_message_and_the_words_around_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    select_in(&view, win, "md-1", "the second option");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            assert!(v.open_quote_popover_from_selection(w, cx));
            let place = v.quote_popover_snapshot().unwrap().place.unwrap();
            assert_eq!(
                place.point,
                Some(ForkPoint {
                    turn: 1,
                    message: ForkMessage::Reply
                })
            );
            assert_eq!((place.thread.as_str(), place.title.as_str()), (THREAD, "Release plan"));
            assert_eq!(place.before, " could ship the first option or ");
            assert_eq!(place.after, " and wait for the review.");
            v.confirm_quote_popover(w, cx);
        });
    });
    win.run_until_parked();
    let staged = view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().staged_quotes);
    assert_eq!(staged.len(), 1);
    let mut quote = staged[0].clone();
    quote.comment = "Is this cheaper?".into();
    let sent = compose_message_with_quotes(&[quote], "");
    assert_eq!(sent, format!("{HEADER}\n> the second option\n\nIs this cheaper?"));
    assert_eq!(
        compose_message_with_quotes(&staged, ""),
        format!("{HEADER}\n> the second option")
    );
}

#[gpui::test]
fn a_sent_thread_quote_shows_the_words_around_it_and_opens_its_message(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
    resume(
        &view,
        win,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let text = shown(&view, win);
    assert!(
        text.contains("…could ship the first option or the second option and wait for the review."),
        "{text}"
    );
    assert!(text.contains("Release plan · reply 1 ● Done"), "{text}");
    assert!(text.contains("Is this cheaper?"), "{text}");
    assert!(!text.contains("text before"), "{text}");
    assert!(
        links(win).contains(&"Open thread Release plan · reply 1, Done".to_string()),
        "{:?}",
        links(win)
    );

    click_drawer_control(&view, win, &format!("thread-link:{THREAD}"));
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        let place = snap.place.unwrap();
        assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Reply)));
    });

    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("t-other".into())));
            m.agent.handle_event(
                parse_agent_event(&json!({"reply":"resumed","thread":"t-other","turns":[
                    {"turn":1,"message":sent,"state":"done","answer":"Yes."}
                ]}))
                .unwrap(),
            );
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"parent","title":"Review the work"},
                    {"thread":"t-other","title":"Other plan","state":"done"},
                    {"thread":THREAD,"title":"Release plan","state":"done","archived":true}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    let text = shown(&view, win);
    assert!(text.contains("Release plan ● Unavailable"), "{text}");
    assert!(
        !links(win).iter().any(|name| name.contains("Release plan")),
        "{:?}",
        links(win)
    );
}

#[gpui::test]
fn a_staged_thread_quote_shows_the_words_around_it_and_opens_its_message(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    select_in(&view, win, "md-1", "the second option");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            assert!(v.open_quote_popover_from_selection(w, cx));
            v.confirm_quote_popover(w, cx);
        });
    });
    win.run_until_parked();
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
    win.run_until_parked();
    assert!(
        links(win).contains(&"Open Release plan · reply 1".to_string()),
        "{:?}",
        links(win)
    );
    let place = quote.source.as_ref().and_then(|s| s.thread.as_ref()).unwrap();
    assert_eq!(place.shown_before(), "…could ship the first option or ");

    click_drawer_control(&view, win, &format!("staged-quote-source-{}", quote.id));
    view.read_with(win, |v, cx| {
        let place = v.model.read(cx).agent.render_snapshot().place.unwrap();
        assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Reply)));
    });
}

#[gpui::test]
fn a_quote_from_the_persons_own_message_names_that_message(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    select_in(&view, win, "turn-user-1", "option");
    let (place, words) = view.read_with(win, |v, cx| {
        let quote = v.selection_quote(v.model.read(cx).agent.state()).unwrap();
        (quote.place.unwrap(), quote.extracted.plain)
    });
    assert_eq!(words, "option");
    assert_eq!(
        place.point,
        Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Message
        })
    );
    assert_eq!((place.before.as_str(), place.after.as_str()), ("Which ", "?"));
    assert!(QuotePlace::parse_header(&place.header().unwrap()).is_some());
}

fn place_in(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    scope: &str,
    words: &str,
) -> (QuotePlace, String) {
    select_in(view, win, scope, words);
    view.read_with(win, |v, cx| {
        let quote = v.selection_quote(v.model.read(cx).agent.state()).unwrap();
        (quote.place.unwrap(), quote.extracted.plain)
    })
}

fn stage(view: &Entity<AgentSurface>, win: &mut VisualTestContext, place: QuotePlace, words: &str) {
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                    preview: words.into(),
                    markdown: words.into(),
                    source: Some(crate::agent::QuoteSource::from_thread(place)),
                    ..Default::default()
                })),
                w,
                cx,
            );
        });
    });
    win.run_until_parked();
}

fn other_place(thread: &str) -> QuotePlace {
    let text = "Keep the other plan short.";
    QuotePlace::record(text, 9..19, thread, reply_point(1), "Other plan").unwrap()
}

fn reply_point(turn: u64) -> Option<ForkPoint> {
    Some(ForkPoint {
        turn,
        message: ForkMessage::Reply,
    })
}

#[gpui::test]
fn the_text_around_a_quote_leaves_out_what_the_drawer_adds_to_links(cx: &mut TestAppContext) {
    let answer = format!(
        "See [the guide](https://example.org/guide) before you merge. Ask [the planner](crowbar-thread://{THREAD}) after that."
    );
    let (view, win) = drawer_with(
        cx,
        json!([{"turn":1,"message":"Which option?","state":"done","answer":answer}]),
    );
    let text = shown(&view, win);
    assert!(text.contains("the guide (example.org/…)"), "{text}");
    assert!(text.contains("Release plan ● Done"), "{text}");
    let (place, words) = place_in(&view, win, "md-1", "before you merge");
    assert_eq!(words, "before you merge");
    assert_eq!(place.before, "See the guide ");
    assert_eq!(place.after, ". Ask the planner after that.");
}

#[gpui::test]
fn the_text_around_a_quote_from_a_sent_message_leaves_out_the_quote_it_carries(cx: &mut TestAppContext) {
    let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let (place, words) = place_in(&view, win, "turn-user-2", "Is this cheaper?");
    assert_eq!(words, "Is this cheaper?");
    assert_eq!(place.before, "the second option\n\n");
    assert_eq!(place.after, "");
}

#[gpui::test]
fn a_quote_from_a_later_part_of_a_reply_reads_the_whole_reply(cx: &mut TestAppContext) {
    let answer = "Check Monday. Check Monday.";
    let (view, win) = drawer_with(
        cx,
        json!([{"turn":1,"message":"Which day?","state":"done","answer":answer,
            "acts":[{"act":"a1","kind":"read","title":"calendar","state":"done","at":13}]}]),
    );
    let scopes = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        (frame.scope_segments("md-1").len(), frame.scope_segments("md-1-1").len())
    });
    assert_eq!(scopes, (1, 1));
    let (first, _) = place_in(&view, win, "md-1", "Monday");
    let (later, words) = place_in(&view, win, "md-1-1", "Monday");
    assert_eq!(words, "Monday");
    assert_eq!(first.point, later.point);
    assert_eq!(
        (first.before.as_str(), first.after.as_str()),
        ("Check ", ".\n\nCheck Monday.")
    );
    assert_eq!(
        (later.before.as_str(), later.after.as_str()),
        ("Check Monday.\n\nCheck ", ".")
    );
    assert_ne!(first, later);
}

#[gpui::test]
fn a_quote_records_the_place_of_the_words_it_sends(cx: &mut TestAppContext) {
    let (view, win) = drawer_with(
        cx,
        json!([{"turn":1,"message":"Which?","state":"done","answer":"red blue\n\nSecond paragraph."}]),
    );
    select_in(&view, win, "md-1", "red ");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            assert!(v.open_quote_popover_from_selection(w, cx));
            let popover = v.quote_popover_snapshot().unwrap();
            assert_eq!(popover.preview, "red");
            assert_eq!(popover.place.unwrap().after, " blue\n\nSecond paragraph.");
            v.cancel_quote_popover(w, cx);
        });
    });
    win.update(|_, cx| {
        view.update(cx, |v, _| {
            let (first, second) = {
                let frame = v.quotes.last_frame.borrow();
                let segments = frame.scope_segments("md-1");
                (segments[0].clone(), segments[1].clone())
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: first.scope,
                anchor: SelectionPoint {
                    segment: first.segment_ix,
                    offset: 4,
                },
                head: SelectionPoint {
                    segment: second.segment_ix,
                    offset: 0,
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
        });
    });
    let (place, words) = view.read_with(win, |v, cx| {
        let quote = v.selection_quote(v.model.read(cx).agent.state()).unwrap();
        (quote.place.unwrap(), quote.extracted.plain)
    });
    assert_eq!(words, "blue");
    assert_eq!(
        (place.before.as_str(), place.after.as_str()),
        ("red ", "\n\nSecond paragraph.")
    );
}

#[gpui::test]
fn a_staged_thread_quotes_row_shows_the_text_around_its_words(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let (place, words) = place_in(&view, win, "md-1", "the second option");
    stage(&view, win, place, &words);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let row = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Edit quote 1"))
        .map(|(_, n)| n.description().unwrap_or_default().to_string())
        .unwrap();
    assert_eq!(
        row,
        "…could ship the first option or the second option and wait for the review."
    );
}

#[gpui::test]
fn ask_in_side_takes_the_selections_place_when_the_person_acts(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    select_in(&view, win, "md-1", "the second option ");
    let action = view.read_with(win, |v, cx| {
        v.with_selection_place(
            ThreadAction::Side {
                thread: THREAD.into(),
                quote: Some(Box::new(crate::agent::controller::SideQuote {
                    preview: "the second option ".into(),
                    markdown: "the second option ".into(),
                    is_code: false,
                    code_language: None,
                    place: None,
                })),
            },
            cx,
        )
    });
    let action = action.unwrap();
    let ThreadAction::Side { quote: Some(quote), .. } = action else {
        panic!("{action:?}");
    };
    assert_eq!(quote.preview, "the second option");
    assert_eq!(quote.place.unwrap().before, " could ship the first option or ");
}

#[gpui::test]
fn following_a_staged_quotes_source_keeps_the_comment_being_written(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    stage(&view, win, other_place("t-other"), "other plan");
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.edit_staged_quote(&quote, w, cx);
            v.quotes.card.begin("Keep this".into(), cx);
        });
    });
    win.run_until_parked();
    click_drawer_control(&view, win, &format!("staged-quote-source-{}", quote.id));
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("t-other"));
    });
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"reply":"resumed","thread":"t-other","turns":[
                    {"turn":1,"message":"Plan?","state":"done","answer":"Keep the other plan short."}
                ]}))
                .unwrap(),
            );
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open(THREAD.into())));
            m.agent.handle_event(
                parse_agent_event(&json!({"reply":"resumed","thread":THREAD,"turns":[
                    {"turn":1,"message":"Which option?","state":"done","answer":ANSWER}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    let staged = view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().staged_quotes);
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].comment, "Keep this");
}

#[gpui::test]
fn a_staged_quote_from_a_missing_or_archived_thread_shows_unavailable(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    stage(&view, win, other_place("t-gone"), "other plan");
    stage(&view, win, other_place("t-other"), "other plan");
    let staged = view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().staged_quotes);
    let target = |view: &Entity<AgentSurface>, win: &mut VisualTestContext, index: usize| {
        let place = staged[index].source.as_ref().unwrap().thread.clone().unwrap();
        view.read_with(win, |v, cx| v.quote_source_target(&place, cx))
    };
    assert_eq!(target(&view, win, 0), None);
    assert_eq!(target(&view, win, 1), Some(("Other plan · reply 1".to_string(), true)));
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&staged[0], w, cx)));
    win.run_until_parked();
    assert!(
        !links(win).iter().any(|name| name.starts_with("Open ")),
        "{:?}",
        links(win)
    );

    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"parent","title":"Review the work"},
                    {"thread":THREAD,"title":"Release plan","state":"done"},
                    {"thread":"t-other","title":"Other plan","state":"done","archived":true}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    assert_eq!(target(&view, win, 1), None);
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&staged[1], w, cx)));
    win.run_until_parked();
    assert!(
        !links(win).iter().any(|name| name.starts_with("Open ")),
        "{:?}",
        links(win)
    );
}

#[gpui::test]
fn shift_tab_reaches_a_staged_quotes_source_and_enter_opens_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let (place, words) = place_in(&view, win, "md-1", "the second option");
    stage(&view, win, place, &words);
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
    win.run_until_parked();
    win.simulate_keystrokes("shift-tab");
    win.run_until_parked();
    let focused = view.read_with(win, |v, cx| v.quotes.card.handle(crate::quote_card::Stop::Source, cx));
    win.update(|w, _| assert!(focused.is_focused(w)));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let place = v.model.read(cx).agent.render_snapshot().place.unwrap();
        assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Reply)));
    });
}

#[test]
fn a_thread_quote_header_needs_its_words_on_the_next_line() {
    use crate::drawer::render::{BubbleBlock, parse_bubble_blocks};

    let kinds = |text: &str| -> Vec<&'static str> {
        parse_bubble_blocks(text)
            .iter()
            .map(|block| match block {
                BubbleBlock::Thread(_) => "thread",
                BubbleBlock::Source { .. } => "source",
                BubbleBlock::Quote(_) => "quote",
                BubbleBlock::Code { .. } => "code",
                BubbleBlock::Text(_) => "text",
            })
            .collect()
    };
    assert_eq!(kinds(&format!("{HEADER}\n> the second option")), ["thread", "quote"]);
    assert_eq!(kinds(&format!("{HEADER}\n```sh\nls\n```")), ["thread", "code"]);
    assert_eq!(kinds(HEADER), ["text"]);
    assert_eq!(kinds(&format!("{HEADER}\n\nLater\n\n> unrelated")), ["text", "quote"]);
}

#[test]
fn a_thread_quote_with_no_words_sends_no_header() {
    let text = "Keep the other plan short.";
    let place = QuotePlace::record(text, 9..19, THREAD, reply_point(1), "Plan").unwrap();
    let quote = crate::agent::StagedQuote {
        id: 1,
        preview: String::new(),
        markdown: "  ".into(),
        is_code: false,
        code_language: None,
        comment: "Why?".into(),
        source: Some(crate::agent::QuoteSource::from_thread(place)),
        images: Vec::new(),
    };
    assert_eq!(compose_message_with_quotes(&[quote], ""), "Why?");
}

fn quote_now(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> crate::drawer::selection::SelectedQuote {
    view.read_with(win, |v, cx| v.selection_quote(v.model.read(cx).agent.state()).unwrap())
}

fn select_between(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    scope: &str,
    from: (usize, usize),
    to: (usize, usize),
) {
    win.update(|_, cx| {
        view.update(cx, |v, _| {
            let segments: Vec<usize> = v
                .quotes
                .last_frame
                .borrow()
                .scope_segments(scope)
                .iter()
                .map(|s| s.segment_ix)
                .collect();
            v.quotes.selection = Some(ThreadSelection {
                scope: scope.into(),
                anchor: SelectionPoint {
                    segment: segments[from.0],
                    offset: from.1,
                },
                head: SelectionPoint {
                    segment: segments[to.0],
                    offset: to.1,
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
        });
    });
}

fn segment_text(view: &Entity<AgentSurface>, win: &mut VisualTestContext, scope: &str, at: usize) -> String {
    view.read_with(win, |v, _| {
        v.quotes.last_frame.borrow().scope_segments(scope)[at]
            .display_text
            .clone()
    })
}

fn sent_for(quote: &crate::drawer::selection::SelectedQuote) -> String {
    compose_message_with_quotes(
        &[crate::agent::StagedQuote {
            id: 1,
            preview: quote.extracted.plain.clone(),
            markdown: quote.extracted.markdown.clone(),
            is_code: quote.extracted.is_code,
            code_language: quote.extracted.code_language.clone(),
            comment: String::new(),
            source: quote.place.clone().map(crate::agent::QuoteSource::from_thread),
            images: Vec::new(),
        }],
        "",
    )
}

#[gpui::test]
fn a_drag_through_a_carried_quotes_added_text_takes_only_words(cx: &mut TestAppContext) {
    let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let excerpt = segment_text(&view, win, "turn-user-2", 1);
    let words_at = excerpt.find("the second option").unwrap();
    select_between(&view, win, "turn-user-2", (1, words_at), (1, excerpt.len()));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "the second option");
    assert_eq!(
        sent_for(&quote),
        "From thread \"Release plan\" (message: crowbar-thread://t-51c79fa368ab#turn-2, \
         text before: \"\", text after: \"\\n\\nIs this cheaper?\"):\n> > the second option"
    );
    select_between(&view, win, "turn-user-2", (0, 2), (1, words_at + 3));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "the");
    assert!(
        !quote.extracted.markdown.contains("Release plan"),
        "{}",
        quote.extracted.markdown
    );
    assert!(
        !quote.extracted.markdown.contains("crowbar-thread"),
        "{}",
        quote.extracted.markdown
    );
}

#[gpui::test]
fn a_selection_in_part_of_a_thread_link_takes_the_whole_link(cx: &mut TestAppContext) {
    let answer = format!("Ask [plan](crowbar-thread://{THREAD}) now.");
    let (view, win) = drawer_with(cx, json!([{"turn":1,"message":"Who?","state":"done","answer":answer}]));
    let shown = segment_text(&view, win, "md-1", 0);
    assert!(shown.starts_with("Ask Release plan"), "{shown}");
    let at = shown.find("Release").unwrap();
    select_between(&view, win, "md-1", (0, at), (0, at + "Release".len()));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "plan");
    assert_eq!(
        sent_for(&quote),
        format!(
            "From thread \"Release plan\" (message: crowbar-thread://{THREAD}#turn-1-reply, \
             text before: \"Ask \", text after: \" now.\"):\n> [plan](crowbar-thread://{THREAD})"
        )
    );
    let status = shown.find("Done").unwrap();
    select_between(&view, win, "md-1", (0, status), (0, status + "Done".len()));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "plan");
    assert_eq!(quote.extracted.markdown, format!("[plan](crowbar-thread://{THREAD})"));
}

#[gpui::test]
fn a_space_before_the_words_is_neither_recorded_nor_sent(cx: &mut TestAppContext) {
    let (view, win) = drawer_with(
        cx,
        json!([{"turn":1,"message":"Which?","state":"done","answer":"Choose red or blue."}]),
    );
    let at = segment_text(&view, win, "md-1", 0).find(" blue").unwrap();
    select_between(&view, win, "md-1", (0, at), (0, at + " blue".len()));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "blue");
    assert_eq!(
        sent_for(&quote),
        format!(
            "From thread \"Release plan\" (message: crowbar-thread://{THREAD}#turn-1-reply, \
             text before: \"Choose red or \", text after: \".\"):\n> blue"
        )
    );
}

#[gpui::test]
fn a_code_quote_keeps_its_indentation_once(cx: &mut TestAppContext) {
    let answer = "Like this:\n\n```rust\nfn f() {\n    let x = 1;\n}\n```";
    let (view, win) = drawer_with(cx, json!([{"turn":1,"message":"How?","state":"done","answer":answer}]));
    let (code, line) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let code = frame
            .scope_segments("md-1")
            .iter()
            .position(|s| s.display_text.contains("let x"))
            .unwrap();
        let line = frame.scope_segments("md-1")[code].display_text.find("    let").unwrap();
        (code, line)
    });
    select_between(
        &view,
        win,
        "md-1",
        (code, line - 1),
        (code, line + "    let x = 1;".len() + 1),
    );
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "    let x = 1;");
    assert_eq!(
        sent_for(&quote),
        format!(
            "From thread \"Release plan\" (message: crowbar-thread://{THREAD}#turn-1-reply, \
             text before: \"Like this:\\n\\nfn f() {{\\n\", text after: \"\\n}}\"):\n```rust\n    let x = 1;\n```"
        )
    );
}

#[gpui::test]
fn a_message_carrying_two_quotes_adds_no_join_for_their_added_text(cx: &mut TestAppContext) {
    let first = QuotePlace::record("Keep the first plan.", 9..14, THREAD, reply_point(1), "Release plan").unwrap();
    let second = QuotePlace::record("Keep the second plan.", 9..15, THREAD, reply_point(1), "Release plan").unwrap();
    let sent = format!(
        "{}\n> first\n\nNote 1\n\n{}\n> second\n\nNote 2",
        first.header().unwrap(),
        second.header().unwrap()
    );
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    select_in(&view, win, "turn-user-2", "second");
    let quote = quote_now(&view, win);
    let place = quote.place.unwrap();
    assert_eq!(quote.extracted.plain, "second");
    assert_eq!(place.before, "first\n\nNote 1\n\n");
    assert_eq!(place.after, "\n\nNote 2");
}

#[test]
fn a_thread_quote_header_and_a_fence_follow_one_rule() {
    use crate::drawer::render::{BubbleBlock, parse_bubble_blocks};

    let blocks = parse_bubble_blocks(&format!("{HEADER}\n```a`b\nnot code"));
    assert!(
        blocks.iter().all(|block| !matches!(block, BubbleBlock::Thread(_))),
        "{blocks:?}"
    );
}

#[gpui::test]
fn tab_to_a_staged_quotes_source_brings_it_into_view(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let (place, words) = place_in(&view, win, "md-1", "the second option");
    stage(&view, win, place, &words);
    win.simulate_resize(size(px(360.), px(320.)));
    win.run_until_parked();
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    click_drawer_control(&view, win, &format!("staged-quote:{}", quote.id));
    win.simulate_input(&"Take a second look at this section.\n".repeat(12));
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let shown = |win: &mut VisualTestContext| {
        let area = win.debug_bounds("staged-material").unwrap();
        let link = win.debug_bounds("staged-quote-source").unwrap();
        area.top() <= link.top() && link.bottom() <= area.bottom()
    };
    assert!(!shown(win), "the source should start out of view");
    win.simulate_keystrokes("shift-tab");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let focused = view.read_with(win, |v, cx| v.quotes.card.handle(crate::quote_card::Stop::Source, cx));
    win.update(|w, _| assert!(focused.is_focused(w)));
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(shown(win), "Tab left the source out of view");
}

mod words_sent {
    use std::ops::Range;

    use proptest::prelude::*;

    use crate::{
        agent::{QuoteSource, StagedQuote, controller::compose_message_with_quotes, quote_place::QuotePlace},
        drawer::{
            render::{BubbleBlock, parse_bubble_blocks},
            selection::{
                BlockKind, DisplaySpan, MessageSegment, SelectionGranularity, SelectionPoint, ThreadSelection,
                quotable, quoted_words,
            },
        },
        markdown,
    };

    const LINK: &str = "https://example.org/x";
    const THREAD_LINK: &str = "crowbar-thread://t-1";
    const ADDED: [char; 8] = ['X', 'Y', 'Z', '●', '(', ')', '…', '/'];

    #[derive(Clone, Debug)]
    enum Piece {
        Words(String),
        Link(String),
        Thread(String),
    }

    #[derive(Clone, Debug)]
    enum Part {
        Prose(Vec<Piece>),
        Heading(u8, String),
        List(Vec<String>),
        Table(Vec<[String; 2]>),
        Carried(String),
        Code(String),
        Diff(Vec<&'static str>),
    }

    struct Atom {
        shown: Range<usize>,
        own: String,
        whole: bool,
    }

    struct Built {
        display: String,
        spans: Vec<DisplaySpan>,
        labels: Vec<Range<usize>>,
        atoms: Vec<Atom>,
        kind: BlockKind,
        join: &'static str,
    }

    impl Built {
        fn new(kind: BlockKind, join: &'static str) -> Self {
            Self {
                display: String::new(),
                spans: Vec::new(),
                labels: Vec::new(),
                atoms: Vec::new(),
                kind,
                join,
            }
        }

        fn words(&mut self, text: &str) {
            for c in text.chars() {
                let start = self.display.len();
                self.display.push(c);
                self.atoms.push(Atom {
                    shown: start..self.display.len(),
                    own: c.to_string(),
                    whole: false,
                });
            }
        }

        fn added(&mut self, text: &str) -> Range<usize> {
            let start = self.display.len();
            self.display.push_str(text);
            start..self.display.len()
        }
    }

    fn own_words() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec!["a", "b", " ", "é", "😀", "Monday", "  "]),
            1..6,
        )
        .prop_map(|pieces| pieces.concat())
    }

    fn label() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(vec!["plan", "the", "guide", "é"]), 1..3)
            .prop_map(|words| words.join(" "))
    }

    fn piece() -> impl Strategy<Value = Piece> {
        prop_oneof![
            3 => own_words().prop_map(Piece::Words),
            1 => label().prop_map(Piece::Link),
            1 => label().prop_map(Piece::Thread),
        ]
    }

    fn part() -> impl Strategy<Value = Part> {
        let code_line = prop::sample::select(vec!["", "  ", "    let x = 1;", "  y  ", "\tz"]);
        prop_oneof![
            4 => prop::collection::vec(piece(), 1..5).prop_map(Part::Prose),
            1 => (1u8..=6, label()).prop_map(|(level, title)| Part::Heading(level, title)),
            1 => prop::collection::vec(label(), 1..4).prop_map(Part::List),
            1 => prop::collection::vec([label(), label()], 1..4).prop_map(Part::Table),
            1 => label().prop_map(Part::Carried),
            2 => prop::collection::vec(code_line, 1..5).prop_map(|lines| Part::Code(lines.join("\n"))),
            2 => prop::collection::vec(
                prop::sample::select(vec![" context", "+added", "-gone", "  indented", " ", "+"]),
                1..5,
            )
            .prop_map(Part::Diff),
        ]
    }

    fn look(link: &str, thread_label: Option<&str>) -> markdown::Look {
        markdown::Look {
            link: Some(link.into()),
            thread_label: thread_label.map(str::to_string),
            ..markdown::Look::default()
        }
    }

    fn build(parts: &[Part]) -> Vec<Built> {
        let mut built: Vec<Built> = Vec::new();
        for (at, part) in parts.iter().enumerate() {
            let join = if at == 0 { "" } else { "\n\n" };
            match part {
                Part::Prose(pieces) => {
                    let mut seg = Built::new(BlockKind::Plain, join);
                    for piece in pieces {
                        match piece {
                            Piece::Words(words) => seg.words(words),
                            Piece::Link(label) => {
                                let start = seg.display.len();
                                seg.words(label);
                                let label_end = seg.display.len();
                                seg.added(" (XY/…)");
                                seg.spans.push(DisplaySpan {
                                    range: start..seg.display.len(),
                                    look: look(LINK, None),
                                    label_end: Some(label_end),
                                    location_start: None,
                                });
                            }
                            Piece::Thread(label) => {
                                let title = seg.added("XYZ X");
                                let chip = title.start..seg.added(" ● ZY").end;
                                seg.spans.push(DisplaySpan {
                                    range: chip.clone(),
                                    look: look(THREAD_LINK, Some(label)),
                                    label_end: Some(title.end),
                                    location_start: None,
                                });
                                seg.atoms.push(Atom {
                                    shown: chip,
                                    own: label.clone(),
                                    whole: true,
                                });
                            }
                        }
                    }
                    built.push(seg);
                }
                Part::Heading(level, title) => {
                    let mut heading = Built::new(BlockKind::Heading(*level), join);
                    heading.words(title);
                    built.push(heading);
                }
                Part::List(items) => {
                    for (ix, words) in items.iter().enumerate() {
                        let kind = BlockKind::ListItem {
                            marker: if ix == 0 { "•" } else { "2." }.into(),
                            depth: ix % 2,
                        };
                        let mut item = Built::new(kind, if ix == 0 { join } else { "\n" });
                        item.words(words);
                        built.push(item);
                    }
                }
                Part::Table(rows) => {
                    for (row_ix, row) in rows.iter().enumerate() {
                        for (col_ix, words) in row.iter().enumerate() {
                            let kind = BlockKind::TableCell {
                                table_ix: at,
                                row_ix,
                                col_ix,
                                col_count: row.len(),
                                headed: true,
                            };
                            let then = match (row_ix, col_ix) {
                                (0, 0) => join,
                                (_, 0) => "\n",
                                _ => "\t",
                            };
                            let mut cell = Built::new(kind, then);
                            cell.words(words);
                            built.push(cell);
                        }
                    }
                }
                Part::Carried(words) => {
                    let mut source = Built::new(BlockKind::Plain, join);
                    let all = source.added("XYZ ● ZZ");
                    source.spans.push(DisplaySpan {
                        range: all.clone(),
                        look: look(THREAD_LINK, None),
                        label_end: Some("XYZ".len()),
                        location_start: None,
                    });
                    source.labels.push(all);
                    built.push(source);
                    let mut excerpt = Built::new(BlockKind::Quote, "\n\n");
                    let before = excerpt.added("…XY ");
                    excerpt.words(words);
                    let after = excerpt.added(" ZY…");
                    excerpt.labels = vec![before, after];
                    built.push(excerpt);
                }
                Part::Code(text) => {
                    let mut seg = Built::new(
                        BlockKind::CodeLine {
                            block_id: format!("code-{at}"),
                            language: Some("sh".into()),
                        },
                        join,
                    );
                    seg.words(text);
                    built.push(seg);
                }
                Part::Diff(lines) => {
                    let kind = BlockKind::CodeLine {
                        block_id: format!("code-{at}"),
                        language: Some("sh".into()),
                    };
                    for (line_at, line) in lines.iter().enumerate() {
                        let (sign, content) = line.split_at(1);
                        let mut sign_seg = Built::new(kind.clone(), if line_at == 0 { join } else { "\n" });
                        sign_seg.words(sign);
                        built.push(sign_seg);
                        let mut content_seg = Built::new(kind.clone(), "");
                        content_seg.words(content);
                        built.push(content_seg);
                    }
                }
            }
        }
        built
    }

    struct Expected {
        words: String,
        code: bool,
    }

    fn expected(built: &[Built], start: SelectionPoint, end: SelectionPoint) -> Option<Expected> {
        if start == end {
            return None;
        }
        let mut text = String::new();
        let mut owns: Vec<Range<usize>> = Vec::new();
        let mut chosen: Vec<Range<usize>> = Vec::new();
        let mut contributed = false;
        for (ix, seg) in built.iter().enumerate() {
            let own: String = seg.atoms.iter().map(|atom| atom.own.as_str()).collect();
            if !own.is_empty() && contributed {
                text.push_str(seg.join);
            }
            contributed |= !own.is_empty();
            let base = text.len();
            owns.push(base..base + own.len());
            let from = match ix.cmp(&start.segment) {
                std::cmp::Ordering::Less => seg.display.len(),
                std::cmp::Ordering::Equal => start.offset,
                std::cmp::Ordering::Greater => 0,
            };
            let to = match ix.cmp(&end.segment) {
                std::cmp::Ordering::Less => seg.display.len(),
                std::cmp::Ordering::Equal => end.offset,
                std::cmp::Ordering::Greater => 0,
            };
            for atom in &seg.atoms {
                let at = text.len();
                text.push_str(&atom.own);
                let taken = if atom.whole {
                    from < atom.shown.end && atom.shown.start < to
                } else {
                    from <= atom.shown.start && atom.shown.end <= to
                };
                if taken {
                    chosen.push(at..text.len());
                }
            }
        }
        let range = chosen.first()?.start..chosen.last()?.end;
        let part = &text[range.clone()];
        let first = part.find(|c: char| !c.is_whitespace())?;
        let core = range.start + first..range.start + part.trim_end().len();
        let block_of = |seg: &Built| match &seg.kind {
            BlockKind::CodeLine { block_id, .. } => Some(block_id.clone()),
            _ => None,
        };
        let meets = |own: &Range<usize>, range: &Range<usize>| {
            !own.is_empty() && own.start < range.end && range.start < own.end
        };
        let core_blocks: Vec<Option<String>> = built
            .iter()
            .zip(&owns)
            .filter(|(_, own)| meets(own, &core))
            .map(|(seg, _)| block_of(seg))
            .collect();
        let code_block = match core_blocks.first() {
            Some(Some(first)) if core_blocks.iter().all(|other| other.as_ref() == Some(first)) => Some(first.clone()),
            _ => None,
        };
        let words = match &code_block {
            Some(id) => {
                let mut rest = range.start;
                while let Some(newline) = text[rest..range.end].find('\n') {
                    if !text[rest..rest + newline].trim().is_empty() {
                        break;
                    }
                    rest += newline + 1;
                }
                let first = built
                    .iter()
                    .zip(&owns)
                    .find(|(seg, own)| block_of(seg).as_ref() == Some(id) && meets(own, &range))
                    .map_or(rest, |(_, own)| own.start);
                let start = rest.max(first);
                start..start + text[start..range.end].trim_end().len()
            }
            None => core,
        };
        Some(Expected {
            words: text[words].to_string(),
            code: code_block.is_some(),
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn the_words_shown_the_place_recorded_and_the_words_sent_are_the_selected_words(
            scopes in prop::collection::vec(prop::collection::vec(part(), 1..4), 1..4),
            pick in any::<usize>(),
            a in any::<usize>(),
            b in any::<usize>(),
        ) {
            let built: Vec<Vec<Built>> = scopes.iter().map(|parts| build(parts)).collect();
            let names: Vec<String> = (0..built.len()).map(|ix| format!("md-1-{ix}")).collect();
            let parts: Vec<(&str, Vec<MessageSegment<'_>>)> = built
                .iter()
                .zip(&names)
                .map(|(segments, name)| {
                    let segments = segments
                        .iter()
                        .enumerate()
                        .map(|(ix, seg)| MessageSegment {
                            segment_ix: ix,
                            display_text: &seg.display,
                            spans: &seg.spans,
                            labels: &seg.labels,
                            block_kind: &seg.kind,
                            join_plain: seg.join,
                            join_markdown: seg.join,
                        })
                        .collect();
                    (name.as_str(), segments)
                })
                .collect();
            let at = pick % built.len();
            let points: Vec<SelectionPoint> = built[at]
                .iter()
                .enumerate()
                .flat_map(|(segment, seg)| {
                    seg.display
                        .char_indices()
                        .map(|(offset, _)| offset)
                        .chain([seg.display.len()])
                        .map(move |offset| SelectionPoint { segment, offset })
                })
                .collect();
            let selection = ThreadSelection {
                scope: names[at].clone(),
                anchor: points[a % points.len()],
                head: points[b % points.len()],
                granularity: SelectionGranularity::Char,
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            };
            let (start, end) = selection.ordered();
            let want = expected(&built[at], start, end);
            let quoted = quoted_words(&parts, &selection);
            prop_assert_eq!(quotable(&parts[at].1, &selection), quoted.is_some());
            let (Some(quoted), Some(want)) = (quoted.as_ref(), want.as_ref()) else {
                prop_assert_eq!(quoted.is_some(), want.is_some(), "{:?}", quoted);
                return Ok(());
            };
            let words = &quoted.text[quoted.words.clone()];
            let extracted = &quoted.extracted;
            prop_assert_eq!(words, want.words.as_str());
            prop_assert_eq!(&extracted.plain, words);
            prop_assert_eq!(extracted.is_code, want.code, "{:?}", words);
            prop_assert!(!words.contains(ADDED), "{words:?}");

            let place = QuotePlace::record(&quoted.text, quoted.words.clone(), "t-1", None, "").unwrap();
            let nth = usize::try_from(place.nth).unwrap() - 1;
            prop_assert_eq!(
                crate::agent::quote_place::places(&quoted.text, &place.before, words, &place.after).nth(nth),
                Some(quoted.words.start)
            );

            let quote = StagedQuote {
                id: 1,
                preview: extracted.plain.clone(),
                markdown: extracted.markdown.clone(),
                is_code: extracted.is_code,
                code_language: extracted.code_language.clone(),
                comment: String::new(),
                source: Some(QuoteSource::from_thread(place.clone())),
                images: Vec::new(),
            };
            let sent = compose_message_with_quotes(&[quote], "");
            let blocks = parse_bubble_blocks(&sent);
            prop_assert_eq!(blocks.len(), 2, "{}", sent);
            let header = BubbleBlock::Thread(Box::new(place.clone()));
            prop_assert_eq!(&blocks[0], &header);
            match (&blocks[1], want.code) {
                (BubbleBlock::Code { language, text }, true) => {
                    prop_assert_eq!(language.as_deref(), Some("sh"));
                    prop_assert_eq!(text.as_str(), words);
                }
                (BubbleBlock::Quote(text), false) => {
                    let shown = markdown::quoted_line(text, &place.before, false);
                    prop_assert_eq!(shown.text.as_str(), words, "{}", sent);
                }
                (other, code) => prop_assert!(false, "code {code}: {other:?} from {sent}"),
            }
        }
    }
}

fn offered(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) -> bool {
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    view.read_with(win, |v, _| {
        v.frame.borrow().controls.iter().any(|(key, _, _)| key == id)
    })
}

fn side_quote() -> Box<crate::agent::controller::SideQuote> {
    Box::new(crate::agent::controller::SideQuote {
        preview: String::new(),
        markdown: String::new(),
        is_code: false,
        code_language: None,
        place: None,
    })
}

#[gpui::test]
fn a_selection_of_only_added_text_offers_no_quote_and_carries_none(cx: &mut TestAppContext) {
    let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
    let answer = "See [the guide](https://example.org/guide) now.   Done.";
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":answer},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let excerpt = segment_text(&view, win, "turn-user-2", 1);
    let words_end = excerpt.find("the second option").unwrap() + "the second option".len();
    let source = segment_text(&view, win, "turn-user-2", 0);
    let reply = segment_text(&view, win, "md-1", 0);
    let host = reply.find(" (example.org").unwrap();
    let host_end = reply.find(") now").unwrap() + 1;
    let gap = reply.find("   Done").unwrap();
    let added = [
        ("turn-user-2", (1, words_end), (1, excerpt.len())),
        ("turn-user-2", (0, 0), (0, source.len())),
        ("md-1", (0, host), (0, host_end)),
        ("md-1", (0, gap), (0, gap + 3)),
    ];
    for (scope, from, to) in added {
        select_between(&view, win, scope, from, to);
        let what = format!("{scope} {from:?}..{to:?}");
        assert!(offered(&view, win, "selection-copy"), "{what}");
        assert!(!offered(&view, win, "selection-quote"), "{what}");
        assert!(
            view.read_with(win, |v, cx| v.selection_quote(v.model.read(cx).agent.state()).is_none()),
            "{what}"
        );
        for action in [
            ThreadAction::Side {
                thread: THREAD.into(),
                quote: Some(side_quote()),
            },
            ThreadAction::AddToConversation {
                thread: THREAD.into(),
                quote: side_quote(),
            },
        ] {
            let carried = view.read_with(win, |v, cx| v.with_selection_place(action, cx));
            assert_eq!(carried, None, "{what}");
        }
        win.update(|w, cx| view.update(cx, |v, cx| assert!(!v.open_quote_popover_from_selection(w, cx))));
    }
    select_in(&view, win, "md-1", "now");
    assert!(offered(&view, win, "selection-quote"));
}

#[test]
fn a_code_line_reached_from_the_space_after_prose_keeps_its_indentation() {
    use crate::drawer::selection::{BlockKind, MessageSegment, SelectionGranularity, quoted_words};

    let code = BlockKind::CodeLine {
        block_id: "c".into(),
        language: Some("rust".into()),
    };
    let segments = vec![
        MessageSegment {
            segment_ix: 0,
            display_text: "Intro ",
            spans: &[],
            labels: &[],
            block_kind: &BlockKind::Plain,
            join_plain: "",
            join_markdown: "",
        },
        MessageSegment {
            segment_ix: 1,
            display_text: "    let x = 1;",
            spans: &[],
            labels: &[],
            block_kind: &code,
            join_plain: "\n\n",
            join_markdown: "\n\n",
        },
    ];
    let selection = ThreadSelection {
        scope: "md-1".into(),
        anchor: SelectionPoint { segment: 0, offset: 5 },
        head: SelectionPoint {
            segment: 1,
            offset: "    let x = 1;".len(),
        },
        granularity: SelectionGranularity::Char,
        anchor_word: 0..0,
        anchor_snippet: None,
        tail_snippet: None,
    };
    let quoted = quoted_words(&[("md-1", segments)], &selection).unwrap();
    assert!(quoted.extracted.is_code);
    assert_eq!(quoted.extracted.plain, "    let x = 1;");
    assert_eq!(quoted.extracted.markdown, "```rust\n    let x = 1;\n```");
    assert_eq!(&quoted.text[quoted.words], "    let x = 1;");
}

#[gpui::test]
fn a_sent_thread_quote_keeps_the_links_in_its_words(cx: &mut TestAppContext) {
    let sent = format!("{HEADER}\n> See [Schedule](crowbar-thread://t-other) first");
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let excerpt = segment_text(&view, win, "turn-user-2", 1).replace('\u{a0}', " ");
    assert!(excerpt.contains("See Other plan ● Done first"), "{excerpt}");
    assert!(
        links(win).contains(&"Open thread Other plan, Done".to_string()),
        "{:?}",
        links(win)
    );
    let raw = segment_text(&view, win, "turn-user-2", 1);
    let from = raw.find("See").unwrap();
    let to = raw.rfind("first").unwrap() + "first".len();
    select_between(&view, win, "turn-user-2", (1, from), (1, to));
    win.update(|_, cx| view.update(cx, |v, cx| assert!(v.copy_text_selection(true, cx))));
    let copied = win.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(copied.contains("[Schedule](crowbar-thread://t-other)"), "{copied}");
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "See Schedule first");
    assert!(
        quote
            .extracted
            .markdown
            .contains("[Schedule](crowbar-thread://t-other)"),
        "{}",
        quote.extracted.markdown
    );
}

#[gpui::test]
fn a_sent_thread_code_quote_quotes_back_as_the_same_code(cx: &mut TestAppContext) {
    let place = QuotePlace::record(
        "def f():\n    return value\n",
        9..25,
        THREAD,
        reply_point(1),
        "Release plan",
    )
    .unwrap();
    let sent = format!("{}\n```python\n    return value\n```", place.header().unwrap());
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which option?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    let code = view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .scope_segments("turn-user-2")
            .into_iter()
            .find(|s| matches!(&s.block_kind, crate::drawer::selection::BlockKind::CodeLine { .. }))
            .map(|s| (s.display_text.clone(), s.block_kind.clone()))
    });
    let (text, kind) = code.expect("a code block");
    assert_eq!(text, "    return value");
    assert!(
        matches!(&kind, crate::drawer::selection::BlockKind::CodeLine { language: Some(l), .. } if l == "python"),
        "{kind:?}"
    );
    let shown = shown(&view, win);
    assert!(shown.contains("Release plan · reply 1"), "{shown}");
    select_in(&view, win, "turn-user-2", "    return value");
    win.update(|_, cx| view.update(cx, |v, cx| assert!(v.copy_text_selection(true, cx))));
    let copied = win.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert_eq!(copied, "```python\n    return value\n```");
    let quote = quote_now(&view, win);
    assert!(quote.extracted.is_code);
    assert_eq!(quote.extracted.code_language.as_deref(), Some("python"));
    assert_eq!(quote.extracted.plain, "    return value");
    assert_eq!(quote.extracted.markdown, "```python\n    return value\n```");
}

#[test]
fn a_code_language_that_cannot_be_written_in_a_fence_is_left_off() {
    use crate::drawer::{
        render::{BubbleBlock, parse_bubble_blocks},
        selection::format_fenced_code,
    };

    let markdown = format_fenced_code(Some("a`b"), "x = 1");
    assert_eq!(markdown, "```\nx = 1\n```");
    let place = QuotePlace::record("x = 1", 0..5, THREAD, reply_point(1), "Plan").unwrap();
    let quote = crate::agent::StagedQuote {
        id: 1,
        preview: "x = 1".into(),
        markdown,
        is_code: true,
        code_language: Some("a`b".into()),
        comment: String::new(),
        source: Some(crate::agent::QuoteSource::from_thread(place)),
        images: Vec::new(),
    };
    let blocks = parse_bubble_blocks(&compose_message_with_quotes(&[quote], ""));
    assert!(
        matches!(blocks.as_slice(), [BubbleBlock::Thread(_), BubbleBlock::Code { .. }]),
        "{blocks:?}"
    );
}

#[test]
fn a_diff_context_lines_space_stays_in_a_quote_of_it() {
    use crate::drawer::selection::{BlockKind, MessageSegment, SelectionGranularity, quotable, quoted_words};

    let diff = BlockKind::CodeLine {
        block_id: "changes".into(),
        language: Some("diff".into()),
    };
    let pieces = [
        ("-", "\n"),
        ("old", ""),
        (" ", "\n"),
        ("context", ""),
        ("+", "\n"),
        ("new", ""),
    ];
    let segments: Vec<MessageSegment<'_>> = pieces
        .iter()
        .enumerate()
        .map(|(at, (text, join))| MessageSegment {
            segment_ix: at,
            display_text: text,
            spans: &[],
            labels: &[],
            block_kind: &diff,
            join_plain: join,
            join_markdown: join,
        })
        .collect();
    let selection = ThreadSelection {
        scope: "changes".into(),
        anchor: SelectionPoint { segment: 2, offset: 0 },
        head: SelectionPoint {
            segment: 5,
            offset: "new".len(),
        },
        granularity: SelectionGranularity::Char,
        anchor_word: 0..0,
        anchor_snippet: None,
        tail_snippet: None,
    };
    assert!(quotable(&segments, &selection));
    let quoted = quoted_words(&[("changes", segments)], &selection).unwrap();
    assert!(quoted.extracted.is_code);
    assert_eq!(quoted.extracted.plain, " context\n+new");
    assert_eq!(quoted.extracted.markdown, "```diff\n context\n+new\n```");
}

#[test]
fn an_empty_selection_in_a_thread_link_quotes_nothing() {
    use crate::drawer::selection::{
        BlockKind, DisplaySpan, MessageSegment, SelectionGranularity, quotable, quoted_words,
    };

    let display = "Ask Release plan \u{a0}●\u{a0}Done now";
    let chip = 4..display.find(" now").unwrap();
    let spans = [DisplaySpan {
        range: chip.clone(),
        look: crate::markdown::Look {
            link: Some("crowbar-thread://t-1".into()),
            thread_label: Some("plan".into()),
            ..crate::markdown::Look::default()
        },
        label_end: Some(4 + "Release plan".len()),
        location_start: None,
    }];
    let segments = vec![MessageSegment {
        segment_ix: 0,
        display_text: display,
        spans: &spans,
        labels: &[],
        block_kind: &BlockKind::Plain,
        join_plain: "",
        join_markdown: "",
    }];
    let at = SelectionPoint {
        segment: 0,
        offset: chip.start + 3,
    };
    let selection = ThreadSelection {
        scope: "md-1".into(),
        anchor: at,
        head: at,
        granularity: SelectionGranularity::Char,
        anchor_word: 0..0,
        anchor_snippet: None,
        tail_snippet: None,
    };
    assert!(!quotable(&segments, &selection));
    assert_eq!(quoted_words(&[("md-1", segments)], &selection), None);
}

fn paste_later(view: &Entity<AgentSurface>, win: &mut VisualTestContext, words: &'static str) {
    let field = view.read_with(win, |v, _| v.quote_comment_entity());
    field.update(win, |field, cx| {
        let delay = cx.background_executor().timer(std::time::Duration::from_secs(2));
        let read = cx.background_executor().spawn(async move {
            delay.await;
            Some(words.into())
        });
        field.receive_comment_paste(read, cx);
    });
    win.run_until_parked();
}

#[gpui::test]
fn a_source_link_waits_for_review_of_a_failed_paste(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let place = other_place("t-other");
    stage(&view, win, place.clone(), "other plan");
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
    win.simulate_input("Keep");
    let label = "Open Other plan · reply 1".to_string();
    assert!(links(win).contains(&label));
    paste_later(&view, win, " this");
    win.simulate_keystrokes("ctrl-a");
    win.executor().advance_clock(std::time::Duration::from_secs(3));
    win.run_until_parked();
    assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
    assert!(!links(win).contains(&label));
    assert!(super::projects::has(win, Role::Label, "Source, Other plan · reply 1"));
    let source = view.read_with(win, |v, cx| v.quotes.card.handle(crate::quote_card::Stop::Source, cx));
    win.simulate_keystrokes("shift-tab");
    win.update(|w, _| assert!(!source.is_focused(w)));
    win.simulate_keystrokes("tab");
    win.update(|w, cx| {
        assert!(view.read(cx).quote_comment_focused(w, cx));
        view.update(cx, |v, cx| v.open_quote_source(&place, w, cx));
        assert_eq!(view.read(cx).model.read(cx).agent.state().thread(), Some(THREAD));
        assert!(view.read(cx).has_quote_popover());
    });
    win.simulate_input("Corrected");
    win.run_until_parked();
    assert!(links(win).contains(&label));
    win.simulate_keystrokes("shift-tab enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-other"));
        assert!(!v.has_quote_popover());
    });
}

#[gpui::test]
fn following_a_source_in_another_thread_waits_for_the_comments_paste(cx: &mut TestAppContext) {
    for by_key in [false, true] {
        let (view, win) = drawer(cx);
        stage(&view, win, other_place("t-other"), "other plan");
        let quote = view.read_with(win, |v, cx| {
            v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
        });
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.edit_staged_quote(&quote, w, cx);
                v.quotes.card.begin("Keep".into(), cx);
            });
        });
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let link = view.read_with(win, |v, _| {
            v.frame
                .borrow()
                .controls
                .iter()
                .find(|(id, _, _)| *id == format!("staged-quote-source-{}", quote.id))
                .map(|(_, bounds, _)| bounds.center())
                .expect("the source link is shown")
        });
        if by_key {
            let source = view.read_with(win, |v, cx| v.quotes.card.handle(crate::quote_card::Stop::Source, cx));
            win.update(|w, cx| w.focus(&source, cx));
        }
        paste_later(&view, win, " this");
        if by_key {
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            win.update(|w, cx| {
                assert!(
                    view.read(cx).quotes.card.comment_focused(w, cx),
                    "the comment takes the keyboard"
                );
            });
            win.simulate_keystrokes("enter");
        } else {
            win.simulate_click(link, gpui::Modifiers::none());
        }
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.model.read(cx).agent.state().thread(), Some(THREAD), "by key {by_key}");
            assert!(v.has_quote_popover(), "by key {by_key}");
            assert!(
                !v.frame
                    .borrow()
                    .controls
                    .iter()
                    .any(|(id, _, _)| id.starts_with("staged-quote-source-"))
            );
        });
        win.executor().advance_clock(std::time::Duration::from_secs(3));
        win.run_until_parked();
        assert_eq!(view.read_with(win, |v, cx| v.quotes.card.comment_text(cx)), "Keep this");
        win.update(|w, cx| view.update(cx, |v, cx| v.confirm_quote_popover(w, cx)));
        win.run_until_parked();
        let staged = view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().staged_quotes);
        assert_eq!(staged[0].comment, "Keep this", "by key {by_key}");
    }
}

#[gpui::test]
fn a_long_thread_title_leaves_room_for_unavailable(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx);
    let title = "A very long thread title that keeps going ".repeat(6);
    let place = QuotePlace::record("Keep the other plan short.", 9..19, "t-gone", reply_point(1), &title).unwrap();
    stage(&view, win, place, "other plan");
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let area = win.debug_bounds("staged-material").unwrap();
    let status = win
        .debug_bounds("staged-quote-source-status")
        .expect("the status is shown");
    assert!(status.size.width > px(40.), "{status:?}");
    assert!(
        area.left() <= status.left() && status.right() <= area.right(),
        "{status:?} {area:?}"
    );
}

#[test]
fn quoted_words_read_at_four_and_a_half_to_one_on_every_surface_in_every_theme() {
    use crate::{
        drawer::render::markdown_view::bubble_fill, drawer::render::quotes::tray_fill, theme::Palette, tokens,
    };

    let palettes = crowbar_theme::builtin_themes()
        .into_iter()
        .map(|theme| (theme.id, Palette::from_colors(&theme.colors)))
        .chain([(
            "studio".into(),
            Palette::from_colors(&crowbar_theme::ThemeColors::studio_neutral()),
        )]);
    let mut lowest = (f64::MAX, String::new());
    for (theme, p) in palettes {
        let surfaces = [
            ("comment card", tokens::block_fill(p)),
            ("staged row", tokens::field_fill(p)),
            ("edit card", tray_fill(p, 0.07)),
            ("sent message", bubble_fill(p)),
        ];
        for (surface, ground) in surfaces {
            for ink in [p.text, p.focus, crate::drawer::render::evidence::link_ink(p)] {
                let (fill, shown) = tokens::quote_mark(p, ground, ink);
                let ratio = crowbar_theme::contrast_ratio(shown, fill);
                assert!(ratio >= 4.5, "{theme} {surface}: {ratio:.2}");
                if ink == p.text && ratio < lowest.0 {
                    lowest = (ratio, format!("{theme} {surface}"));
                }
                let mut selection: gpui::Hsla = gpui::rgb(p.focus).into();
                selection.a = if p.is_dark() { 0.34 } else { 0.24 };
                assert_ne!(gpui::Hsla::from(gpui::rgb(fill)), selection, "{theme} {surface}");
            }
        }
    }
    eprintln!("lowest {:.2} on {}", lowest.0, lowest.1);
}

struct Drawn {
    text: String,
    shown: crate::quote_card::drawn::Shown,
    lines: usize,
    used: usize,
    sizes: Vec<gpui::Pixels>,
    line: gpui::Pixels,
    bounds: Option<gpui::Bounds<gpui::Pixels>>,
}

fn drawn_layouts(win: &mut VisualTestContext) -> Vec<Drawn> {
    crate::quote_card::drawn::take();
    win.update(|w, _| w.refresh());
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    crate::quote_card::drawn::take()
        .into_iter()
        .filter_map(|(layout, shown, lines)| {
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let laid = layout.line_layouts();
                let used: usize = laid.iter().map(|line| line.wrap_boundaries.len() + 1).sum();
                let sizes = laid.iter().map(|line| line.unwrapped_layout.font_size).collect();
                (layout.text(), used, sizes, layout.line_height())
            }));
            let bounds = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| layout.bounds())).ok();
            read.ok().map(|(text, used, sizes, line)| Drawn {
                text,
                shown,
                lines,
                used,
                sizes,
                line,
                bounds,
            })
        })
        .collect()
}

fn drawn_excerpts(win: &mut VisualTestContext) -> Vec<(String, crate::quote_card::drawn::Shown, usize, usize)> {
    drawn_layouts(win)
        .into_iter()
        .map(|drawn| (drawn.text, drawn.shown, drawn.lines, drawn.used))
        .collect()
}

#[test]
fn a_mixed_font_code_quote_draws_the_text_after_its_words_on_every_card() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let words = ["mmmmmm"; 60].join(" ");
    let line = format!("{} {words} {}", "l".repeat(30), "l".repeat(30));
    let answer = format!("Run this:\n\n```sh\n{line}\n```");
    let (view, win) = drawer_with(
        &mut cx,
        json!([{"turn":1,"message":"How?","state":"done","answer":answer}]),
    );
    win.simulate_resize(size(px(360.), px(800.)));
    win.run_until_parked();
    let check = |win: &mut VisualTestContext, surface: &str| {
        let drawn = drawn_excerpts(win);
        assert!(!drawn.is_empty(), "{surface}: no excerpt drawn");
        for (text, shown, lines, used) in drawn {
            let fitted = format!("{}{}{}", shown.before, shown.words, shown.after);
            assert_eq!(text, fitted, "{surface}: the drawn excerpt was cut again");
            assert!(shown.after.contains("lll"), "{surface}: {shown:?}");
            assert!(
                shown.words.starts_with('m') && shown.words.ends_with('m'),
                "{surface}: {shown:?}"
            );
            assert!(used <= lines, "{surface}: {used} of {lines} lines");
        }
    };
    select_in(&view, win, "md-1", &words);
    win.update(|w, cx| view.update(cx, |v, cx| assert!(v.open_quote_popover_from_selection(w, cx))));
    win.run_until_parked();
    check(win, "comment card");
    win.update(|w, cx| view.update(cx, |v, cx| v.confirm_quote_popover(w, cx)));
    win.run_until_parked();
    let quote = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
    });
    assert!(quote.is_code);
    check(win, "staged row");
    win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
    win.run_until_parked();
    check(win, "edit card");
}

#[test]
fn a_thread_quotes_excerpt_fits_its_lines_on_every_card_at_every_text_size() {
    use crate::{drawer::style, tokens, ui::text_sizes};

    let words = ["mmmmmm"; 60].join(" ");
    let line = format!("{} {words} {}", "l".repeat(30), "l".repeat(30));
    for (code, answer) in [
        (false, line.clone()),
        (true, format!("Run this:\n\n```sh\n{line}\n```")),
    ] {
        let mut grown: [Vec<f64>; 3] = Default::default();
        for pixels in text_sizes::WALK {
            let platform = gpui_platform::current_platform(true);
            let mut cx =
                TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
            cx.update(crowbar_ui::load_fonts);
            let (view, win) = drawer_with(
                &mut cx,
                json!([{"turn":1,"message":"How?","state":"done","answer":answer}]),
            );
            let model = view.read_with(win, |v, _| v.model.clone());
            let p = text_sizes::set(&model, pixels, win);
            assert_eq!(p.text_size().px(), pixels);
            let window = gpui::Bounds::new(gpui::point(px(0.), px(0.)), size(px(360.), px(800.)));
            let mut check = |win: &mut VisualTestContext, surface: usize, text: gpui::Pixels, row: gpui::Pixels| {
                let at = format!(
                    "{} at {pixels}, code {code}",
                    ["comment card", "staged row", "edit card"][surface]
                );
                let (holder, below) = match surface {
                    0 => (window, win.debug_bounds("quote-card-comment")),
                    1 => (win.debug_bounds("staged-material").unwrap(), None),
                    _ => (
                        win.debug_bounds("staged-quote-open").unwrap(),
                        win.debug_bounds("staged-quote-comment"),
                    ),
                };
                let drawn = drawn_layouts(win);
                assert!(!drawn.is_empty(), "{at}: no excerpt drawn");
                for excerpt in drawn {
                    let shown = &excerpt.shown;
                    let fitted = format!("{}{}{}", shown.before, shown.words, shown.after);
                    assert_eq!(excerpt.text, fitted, "{at}: the drawn excerpt was cut again");
                    assert!(
                        shown.words.starts_with('m') && shown.words.ends_with('m'),
                        "{at}: {shown:?}"
                    );
                    assert!(
                        excerpt.used <= excerpt.lines,
                        "{at}: {} of {} lines",
                        excerpt.used,
                        excerpt.lines
                    );
                    assert!(
                        excerpt.sizes.iter().all(|size| *size == text),
                        "{at}: {:?}",
                        excerpt.sizes
                    );
                    assert_eq!(excerpt.line, row, "{at}");
                    assert!(row >= text, "{at}: {text:?} in lines of {row:?}");
                    let bounds = excerpt
                        .bounds
                        .unwrap_or_else(|| panic!("{at}: the excerpt was not drawn"));
                    assert!(
                        bounds.size.height + px(0.5) >= row * excerpt.used as f32,
                        "{at}: {bounds:?} for {} lines of {row:?}",
                        excerpt.used
                    );
                    assert!(
                        bounds.left() + px(0.5) >= holder.left()
                            && bounds.right() <= holder.right() + px(0.5)
                            && bounds.top() + px(0.5) >= holder.top()
                            && bounds.bottom() <= holder.bottom() + px(0.5),
                        "{at}: {bounds:?} outside {holder:?}"
                    );
                    if surface != 1 {
                        let below = below.unwrap_or_else(|| panic!("{at}: no comment"));
                        assert!(
                            bounds.bottom() <= below.top() + px(0.5),
                            "{at}: {bounds:?} over {below:?}"
                        );
                    }
                    grown[surface].push(f64::from(f32::from(text)));
                }
            };
            select_in(&view, win, "md-1", &words);
            win.update(|w, cx| view.update(cx, |v, cx| assert!(v.open_quote_popover_from_selection(w, cx))));
            win.run_until_parked();
            check(win, 0, p.interface.px(tokens::SMALL), p.interface.line(18.));
            win.update(|w, cx| view.update(cx, |v, cx| v.confirm_quote_popover(w, cx)));
            win.run_until_parked();
            let quote = view.read_with(win, |v, cx| {
                v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
            });
            assert_eq!(quote.is_code, code);
            let staged = if code {
                p.mono.px(style::META)
            } else {
                p.interface.px(style::SMALL)
            };
            check(win, 1, staged, p.interface.line(16.));
            win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
            win.run_until_parked();
            check(win, 2, p.interface.px(style::SMALL), p.interface.line(18.));
        }
        for (surface, sizes) in grown.iter().enumerate() {
            assert_eq!(sizes.len(), 3, "surface {surface}, code {code}: {sizes:?}");
            assert!(
                sizes[0] < sizes[1] && sizes[1] < sizes[2],
                "surface {surface}, code {code}: {sizes:?}"
            );
        }
    }
}
