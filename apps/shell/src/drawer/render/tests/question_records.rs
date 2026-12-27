// SPDX-License-Identifier: MIT
use super::{child_drawer, click_drawer_control, press_and_hold, projects::deliver, text_size};
use crate::drawer::{AgentSurface, style};
use gpui::{Bounds, Entity, Pixels, Role, TestAppContext, VisualTestContext, point, px, size};
use serde_json::{Value, json};

const HEIGHT: f32 = 1600.;
const LONG_WORD: &str = "/var/lib/worker/journals/regional/worker-0007/session-persistence/segments/\
    0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000004711.journal";

fn long_answer() -> String {
    "Wait for the lock for up to five seconds, then try again on the next tick. ".repeat(8)
}

fn open(cx: &mut TestAppContext, width: f32, text: u8) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_intent(crate::agent::AgentIntent::DrawerOpened);
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active.text_size = text_size(text);
        m.themes = Some(catalog);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1900., false, cx));
    win.simulate_resize(size(px(width), px(HEIGHT)));
    win.run_until_parked();
    (view, win)
}

fn question(id: &str, asked: &[(&str, Option<&str>)], state: &str, answer: Option<&str>) -> Value {
    let questions = asked
        .iter()
        .enumerate()
        .map(|(index, (prompt, answer))| json!({"id": format!("q-{index}"), "prompt": prompt, "answer": answer}))
        .collect::<Vec<_>>();
    json!({"request": id, "kind": "question", "title": "Question", "questions": questions,
        "answers": [{"answer": "no", "name": "Skip"}], "state": state, "answer": answer})
}

fn answered(id: &str, prompt: &str, answer: &str) -> Value {
    question(id, &[(prompt, Some(answer))], "answered", Some(answer))
}

fn of_helper(mut request: Value) -> Value {
    request["subagent"] = "helper".into();
    request
}

fn titled(mut request: Value, title: &str) -> Value {
    request["title"] = title.into();
    request
}

fn resume(view: &Entity<AgentSurface>, win: &mut VisualTestContext, requests: Value) {
    deliver(
        view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[{
            "turn":1,"state":"done","message":"Set up the store","answer":"The store is ready.",
            "subagents":[{"subagent":"helper","title":"Check the worker","state":"done",
                "messages":[{"role":"answer","text":"Checked."}]}],
            "requests":requests
        }]}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
}

fn labelled(win: &mut VisualTestContext, role: Role) -> Vec<(String, Bounds<Pixels>)> {
    let scale = win.update(|w, _| w.scale_factor());
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| {
            let rect = node.bounds()?;
            let corner = |x: f64, y: f64| point(px(x as f32 / scale), px(y as f32 / scale));
            Some((
                node.label()?.to_owned(),
                Bounds::from_corners(corner(rect.x0, rect.y0), corner(rect.x1, rect.y1)),
            ))
        })
        .collect()
}

fn said(win: &mut VisualTestContext) -> Vec<String> {
    labelled(win, Role::Label).into_iter().map(|(label, _)| label).collect()
}

fn pairs(win: &mut VisualTestContext) -> Vec<(String, Bounds<Pixels>)> {
    let mut pairs = labelled(win, Role::Label);
    pairs.retain(|(label, _)| label.starts_with("Question: ") || label.starts_with("Answer: "));
    pairs
}

fn segments(view: &Entity<AgentSurface>, win: &mut VisualTestContext, scope: &str) -> Vec<(String, Bounds<Pixels>)> {
    view.read_with(win, |v, _| {
        v.selection_frame_handles()
            .1
            .borrow()
            .scope_segments(scope)
            .iter()
            .map(|segment| (segment.display_text.clone(), segment.bounds))
            .collect()
    })
}

fn columns(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        [frame.thread_area, frame.subagent_area]
            .into_iter()
            .flatten()
            .map(|area| {
                let inset = px(style::column_inset(area.size.width.into()));
                Bounds::from_corners(
                    point(area.left() + inset, area.top()),
                    point(area.right() - inset, area.bottom()),
                )
            })
            .collect()
    })
}

#[track_caller]
fn assert_in_a_column(what: &str, part: Bounds<Pixels>, columns: &[Bounds<Pixels>], place: &str) {
    assert!(
        columns
            .iter()
            .any(|column| part.left() + px(1.) >= column.left() && part.right() <= column.right() + px(1.)),
        "{what} {part:?} leaves {columns:?} {place}"
    );
}

#[gpui::test]
fn a_long_question_and_answer_wrap_inside_their_column_at_every_width_and_text_size(cx: &mut TestAppContext) {
    let long = long_answer();
    let requests = json!([
        question("r-long", &[(&long, Some(&long))], "answered", Some(&long)),
        question("r-word", &[(LONG_WORD, Some(LONG_WORD))], "answered", Some(LONG_WORD)),
        of_helper(question(
            "r-sub",
            &[(&long, Some(LONG_WORD))],
            "answered",
            Some(LONG_WORD)
        )),
        question(
            "r-kept",
            &[("Which store?", None), (LONG_WORD, None)],
            "answered",
            Some(&long)
        ),
    ]);
    for text in [13, 20] {
        let (view, win) = open(cx, 360., text);
        resume(&view, win, requests.clone());
        for (width, pane) in [(360., false), (1900., false), (1900., true), (760., true), (360., true)] {
            win.simulate_resize(size(px(width), px(HEIGHT)));
            win.run_until_parked();
            let open = view.read_with(win, |v, _| v.frame.borrow().subagent_area.is_some());
            if pane != open {
                let control = if pane { "subagent:helper" } else { "subagent-close" };
                click_drawer_control(&view, win, control);
            }
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            let place = format!("at {width} px, text {text}, pane {pane}");
            let columns = columns(&view, win);
            let line = px(19. * f32::from(text) / 13.);

            let shown = pairs(win);
            assert!(!shown.is_empty(), "no question {place}");
            for (label, bounds) in &shown {
                assert_in_a_column(label, *bounds, &columns, &place);
            }
            for (label, bounds) in labelled(win, Role::Label) {
                if label.starts_with("Subagent · ") {
                    assert_in_a_column(&label, bounds, &columns, &place);
                }
            }
            let mut wrapped = 0;
            let scopes = [
                "r-long:0",
                "r-word:0",
                "r-sub:0",
                "pane:r-sub:0",
                "r-kept:0",
                "r-kept:1",
                "r-kept:kept",
            ];
            for scope in scopes {
                for (words, bounds) in segments(&view, win, &format!("answered-question:{scope}")) {
                    assert_in_a_column(&words, bounds, &columns, &place);
                    if words.len() > 100 {
                        assert!(bounds.size.height > line * 1.5, "{words} is one line {place}");
                        wrapped += 1;
                    }
                }
            }
            assert!(wrapped >= 2, "{wrapped} long parts {place}");
        }
    }
}

#[gpui::test]
fn each_question_is_followed_by_its_own_answer_with_no_card_heading_or_filler(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    resume(
        &view,
        win,
        json!([
            question(
                "r-several",
                &[
                    ("Which store?", Some("SQLite")),
                    ("Which checks?", Some("Clippy, Tests")),
                    ("What is the file called?", Some("jobs.db, beside the config")),
                ],
                "answered",
                Some("Which store?: SQLite; Which checks?: Clippy, Tests; What is the file…"),
            ),
            titled(
                answered("r-worker", "Which queue?", "The slow one"),
                "Worker from an earlier turn · Queue"
            ),
        ]),
    );
    let said = said(win);
    for pair in [
        "Question: Which store? Answer: SQLite",
        "Question: Which checks? Answer: Clippy, Tests",
        "Question: What is the file called? Answer: jobs.db, beside the config",
        "Question: Which queue? Answer: The slow one",
        "Worker from an earlier turn · Queue",
    ] {
        assert!(said.iter().any(|label| label == pair), "{pair} in {said:?}");
    }
    assert!(
        !said
            .iter()
            .any(|label| label.contains("Request · ") || label.contains("Answered:") || label == "Question"),
        "{said:?}"
    );
    let words = |view: &Entity<AgentSurface>, win: &mut VisualTestContext, scope: &str| {
        segments(view, win, scope)
            .into_iter()
            .map(|(words, _)| words)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        words(&view, win, "answered-question:r-several:1"),
        ["Which checks?", "Clippy, Tests"]
    );
    let [question, answer] = segments(&view, win, "answered-question:r-several:2")
        .try_into()
        .unwrap();
    assert!(question.1.bottom() <= answer.1.top(), "{question:?} above {answer:?}");
}

#[gpui::test]
fn a_record_kept_before_each_question_had_an_answer_shows_its_questions_and_that_answer(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    let kept = "Storage: SQLite; Checks: Clippy, Tests";
    resume(
        &view,
        win,
        json!([
            question(
                "r-old",
                &[("Which store?", None), ("Which checks?", None)],
                "answered",
                Some(kept)
            ),
            question("r-one", &[("Which queue?", None)], "answered", Some("The slow one")),
            question(
                "r-part",
                &[("Which fruit?", Some("Pear")), ("Which colour?", None)],
                "answered",
                Some("Fruit: Pear; Colour: Blue")
            ),
        ]),
    );
    let said = said(win);
    for label in [
        "Question: Which store?",
        "Question: Which checks?",
        "Answer: Storage: SQLite; Checks: Clippy, Tests",
        "Question: Which queue? Answer: The slow one",
        "Question: Which fruit? Answer: Pear",
        "Question: Which colour?",
        "Answer: Fruit: Pear; Colour: Blue",
    ] {
        assert!(said.iter().any(|found| found == label), "{label} in {said:?}");
    }
    let shown = segments(&view, win, "answered-question:r-old:kept");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, kept);
    let last = segments(&view, win, "answered-question:r-old:1");
    assert!(last[0].1.bottom() <= shown[0].1.top());
}

#[gpui::test]
fn a_skipped_or_withdrawn_question_says_so_and_a_subagents_names_the_subagent(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    resume(
        &view,
        win,
        json!([
            question("r-skip", &[("Keep finished jobs?", None)], "answered", Some("no")),
            question(
                "r-gone",
                &[("Which queue?", None), ("Which lock?", None)],
                "withdrawn",
                None
            ),
            of_helper(question(
                "r-sub-skip",
                &[("Retry the worker?", None)],
                "answered",
                Some("no")
            )),
            of_helper(question("r-sub-gone", &[("Stop the worker?", None)], "withdrawn", None)),
            of_helper(answered("r-sub", "Which worker?", "The second")),
        ]),
    );
    let expected = [
        "Question: Keep finished jobs? Skipped",
        "Question: Which queue? Withdrawn",
        "Question: Which lock? Withdrawn",
        "Question: Retry the worker? Skipped",
        "Question: Stop the worker? Withdrawn",
        "Question: Which worker? Answer: The second",
    ];
    let said_in_thread = said(win);
    for label in expected {
        assert!(
            said_in_thread.iter().any(|found| found == label),
            "{label} in {said_in_thread:?}"
        );
    }
    assert_eq!(
        said_in_thread
            .iter()
            .filter(|label| *label == "Subagent · Check the worker")
            .count(),
        3,
        "{said_in_thread:?}"
    );

    win.simulate_resize(size(px(360.), px(HEIGHT)));
    click_drawer_control(&view, win, "subagent:helper");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let said_in_pane = said(win);
    for label in &expected[3..] {
        assert!(
            said_in_pane.iter().any(|found| found == label),
            "{label} in {said_in_pane:?}"
        );
    }
    assert!(
        !said_in_pane
            .iter()
            .any(|label| label.starts_with("Subagent · ") || expected[..3].contains(&label.as_str())),
        "{said_in_pane:?}"
    );
}

#[gpui::test]
fn an_answer_of_no_or_never_reads_as_the_answer_and_a_skipped_question_as_skipped(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    resume(
        &view,
        win,
        json!([
            question(
                "r-old-never",
                &[("When should it run?", None)],
                "answered",
                Some("never")
            ),
            question("r-old-reply", &[("Which mode?", None)], "answered", Some("reply")),
            answered("r-no", "Should jobs retry?", "no"),
            answered("r-never", "When should it retry?", "never"),
            question("r-skip", &[("Keep finished jobs?", None)], "answered", Some("no")),
        ]),
    );
    let said = said(win);
    for label in [
        "Question: When should it run? Answer: never",
        "Question: Which mode? Answer: reply",
        "Question: Should jobs retry? Answer: no",
        "Question: When should it retry? Answer: never",
        "Question: Keep finished jobs? Skipped",
    ] {
        assert!(said.iter().any(|found| found == label), "{label} in {said:?}");
    }
}

#[gpui::test]
fn a_subagents_long_answer_beside_its_pane_has_its_own_words_and_toggle_in_each(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 1900., 13);
    let whole = long_answer().repeat(3);
    resume(
        &view,
        win,
        json!([of_helper(answered("r-sub", "What about the lock?", whole.trim()))]),
    );
    click_drawer_control(&view, win, "subagent:helper");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    for scope in ["answered-question:r-sub:0", "answered-question:pane:r-sub:0"] {
        let words = segments(&view, win, scope);
        assert_eq!(words.len(), 2, "{scope}: {words:?}");
    }
    let toggles = |win: &mut VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let mut toggles = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("Show all of it"))
            .map(|(id, node)| (node.bounds().map(|rect| rect.x0 as i64), *id == tree.focus))
            .collect::<Vec<_>>();
        toggles.sort();
        toggles
    };
    assert_eq!(toggles(win).len(), 2);
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    let mut reached = std::collections::BTreeSet::new();
    for _ in 0..80 {
        win.simulate_keystrokes("tab");
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        reached.extend(toggles(win).iter().position(|(_, focused)| *focused));
    }
    assert_eq!(
        reached.into_iter().collect::<Vec<_>>(),
        [0, 1],
        "Tab reaches each toggle"
    );
}

#[gpui::test]
fn eight_questions_answered_in_a_row_read_as_one_short_group(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    let requests = (1..=8)
        .map(|n| {
            answered(
                &format!("r-{n}"),
                &format!("Question {n} of the setup?"),
                &format!("Choice {n}"),
            )
        })
        .collect::<Vec<_>>();
    resume(&view, win, json!(requests));
    let pairs = pairs(win);
    assert_eq!(pairs.len(), 8, "{pairs:?}");
    let height = pairs[7].1.bottom() - pairs[0].1.top();
    assert!(height <= px(8. * 48.), "{height:?} for eight answered questions");
    for pair in pairs.windows(2) {
        let gap = pair[1].1.top() - pair[0].1.bottom();
        assert!(gap >= px(4.) && gap <= px(8.5), "{gap:?} between {pair:?}");
    }
}

#[gpui::test]
fn another_requests_long_status_stays_in_its_card_beside_a_whole_heading(cx: &mut TestAppContext) {
    let choice = "Allow every command in this project that starts with cargo test --locked --all-features";
    for text in [13, 20] {
        let (view, win) = open(cx, 360., text);
        resume(
            &view,
            win,
            json!([{"request":"r-run","kind":"command","title":"Run a command","detail":"cargo test",
                "answers":[{"answer":"always","name":choice},{"answer":"no","name":"Reject"}],
                "state":"answered","answer":"always"}]),
        );
        let columns = columns(&view, win);
        let labels = labelled(win, Role::Label);
        let find = |name: &str| {
            labels
                .iter()
                .find(|(label, _)| label == name)
                .unwrap_or_else(|| panic!("{name} in {labels:?}"))
                .1
        };
        let heading = find("Request · Run a command");
        let status = find(&format!("Answered: {choice}"));
        let place = format!("at text {text}");
        assert_in_a_column("heading", heading, &columns, &place);
        assert_in_a_column("status", status, &columns, &place);
        assert!(!heading.intersects(&status), "{heading:?} over {status:?} {place}");
        assert!(
            heading.size.width >= px(f32::from(text) * 8.),
            "{heading:?} is squeezed {place}"
        );
    }
}

#[gpui::test]
fn a_very_long_answer_shows_its_first_lines_until_all_of_it_is_asked_for_by_keyboard(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    let whole = long_answer().repeat(3);
    let whole = whole.trim();
    resume(
        &view,
        win,
        json!([
            answered("r-short", "Which store?", "SQLite"),
            answered("r-lines", "Any notes?", "Keep a week.\r\nThen delete."),
            answered("r-long", "What about the lock?", whole)
        ]),
    );
    let answer = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
        segments(view, win, "answered-question:r-long:0")[1].0.clone()
    };
    let buttons = |win: &mut VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label().is_some_and(|l| l.ends_with("ll of it")))
            .map(|(id, node)| (node.label().unwrap().to_owned(), node.is_expanded(), *id == tree.focus))
            .collect::<Vec<_>>()
    };
    let first = answer(&view, win);
    assert!(first.ends_with('…') && first.len() < whole.len(), "{first}");
    assert_eq!(buttons(win), [("Show all of it".to_owned(), Some(false), false)]);
    assert!(
        said(win)
            .iter()
            .any(|label| *label == format!("Question: What about the lock? Answer: {whole}"))
    );

    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    for _ in 0..40 {
        win.simulate_keystrokes("tab");
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        if buttons(win).iter().any(|(_, _, focused)| *focused) {
            break;
        }
    }
    assert_eq!(
        buttons(win),
        [("Show all of it".to_owned(), Some(false), true)],
        "Tab reaches it"
    );
    press_and_hold(win, "enter");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert_eq!(answer(&view, win), whole);
    assert_eq!(buttons(win), [("All of it".to_owned(), Some(true), true)]);

    press_and_hold(win, "space");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert_eq!(answer(&view, win), first);
    assert_eq!(buttons(win), [("Show all of it".to_owned(), Some(false), true)]);

    click_drawer_control(&view, win, "request-whole:r-long");
    assert_eq!(answer(&view, win), whole);
}

#[gpui::test]
fn the_codex_request_from_lever_shows_each_answer_in_the_thread_and_the_subagents_pane(cx: &mut TestAppContext) {
    let (view, win) = open(cx, 420., 13);
    let request: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../libs/crowbar-protocol/tests/fixtures/codex-question.json"
    )))
    .unwrap();
    let mut helper = of_helper(request.clone());
    helper["request"] = "r-helper".into();
    let mut skipped = request.clone();
    skipped["request"] = "r-skip".into();
    skipped["answer"] = "no".into();
    for q in skipped["questions"].as_array_mut().unwrap() {
        q.as_object_mut().unwrap().remove("answer");
    }
    resume(&view, win, json!([request, helper, skipped]));
    let answers = [
        "Question: Which draft? Answer: Latest",
        "Question: Which section? Answer: Recovery",
    ];
    let shown = said(win);
    for label in answers {
        assert_eq!(shown.iter().filter(|found| *found == label).count(), 2, "{shown:?}");
    }
    for label in ["Question: Which draft? Skipped", "Question: Which section? Skipped"] {
        assert!(shown.iter().any(|found| found == label), "{shown:?}");
    }
    let has_action = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            frame
                .controls
                .iter()
                .any(|(id, _, _)| id.starts_with("burst:") || id.starts_with("act:"))
        })
    };
    assert!(!has_action(&view, win));
    win.simulate_resize(size(px(360.), px(HEIGHT)));
    click_drawer_control(&view, win, "subagent:helper");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let shown = said(win);
    for label in answers {
        assert_eq!(shown.iter().filter(|found| *found == label).count(), 1, "{shown:?}");
    }
    assert!(!has_action(&view, win));
}
