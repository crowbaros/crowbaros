// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::render::tests::projects::deliver;

#[gpui::test]
fn a_sent_thread_quote_reads_copies_and_quotes_the_words_selected_in_the_reply(cx: &mut TestAppContext) {
    for (answer, words, markdown) in [
        ("## Options", "Options", "> ## Options"),
        (
            "### **Près** de C# et `Rust`",
            "Près de C# et Rust",
            "> ### **Près** de C# et `Rust`",
        ),
        ("- one\n- two", "one\ntwo", "> - one\n> - two"),
        (
            "1. One\n   continued\n2. Two",
            "One\ncontinued\nTwo",
            "> 1. One\n>    continued\n> 2. Two",
        ),
        (
            "| A | B |\n| --- | --- |\n| é | 3 |",
            "A\tB\né\t3",
            "> | A | B |\n> | --- | --- |\n> | é | 3 |",
        ),
        ("| A |\n| --- |\n| B |", "A\nB", "> | A |\n> | --- |\n> | B |"),
        (
            "| tea \\| mint | **café** |",
            "tea | mint\tcafé",
            "> | tea \\| mint | **café** |",
        ),
        ("> words", "words", "> > words"),
        ("> > a\n> - b", "> a\n- b", "> > > a\n> > - b"),
        (
            "Try this.\n\n```sh\n  echo '**hi**'\n\n  echo ok\n```",
            "Try this.\n\n  echo '**hi**'\n\n  echo ok",
            "> Try this.\n>\n> ```sh\n>   echo '**hi**'\n>\n>   echo ok\n> ```",
        ),
        (
            "````md\n```\n# Keep this\n> raw\n```\n````\n\n**Then** choose.",
            "```\n# Keep this\n> raw\n```\n\nThen choose.",
            "> ````md\n> ```\n> # Keep this\n> > raw\n> ```\n> ````\n>\n> **Then** choose.",
        ),
    ] {
        let question = json!({"turn":1,"message":"How?","state":"done","answer":answer});
        let (view, win) = drawer_with(cx, json!([question]));
        let end = view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let segments = frame.scope_segments("md-1");
            (segments.len() - 1, segments.last().unwrap().display_text.len())
        });
        select_between(&view, win, "md-1", (0, 0), end);
        let quote = quote_now(&view, win);
        assert_eq!(quote.extracted.plain, words);
        let sent = sent_for(&quote);
        assert_eq!(sent, format!("{}\n{markdown}", quote.place.unwrap().header().unwrap()));
        resume(
            &view,
            win,
            json!([question,{"turn":2,"message":sent,"state":"done","answer":"Yes."}]),
        );
        assert_eq!(segment_text(&view, win, "turn-user-2", 1), words, "{sent}");
        select_in(&view, win, "turn-user-2", words);
        win.update(|_, cx| view.update(cx, |v, cx| assert!(v.copy_text_selection(false, cx))));
        assert_eq!(
            win.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            words
        );
        let carried = quote_now(&view, win);
        assert_eq!(carried.extracted.plain, words);
        let again = sent_for(&carried);
        resume(
            &view,
            win,
            json!([question,{"turn":2,"message":sent,"state":"done","answer":"Yes."},{"turn":3,"message":again,"state":"done","answer":"Ok."}]),
        );
        assert_eq!(segment_text(&view, win, "turn-user-3", 1), words, "{again}");
    }
}

#[gpui::test]
fn quoted_table_cells_show_a_space_but_copy_a_tab_and_leave_code_alone(cx: &mut TestAppContext) {
    let header = QuotePlace::record(
        "a",
        0..1,
        THREAD,
        Some(ForkPoint {
            turn: 1,
            message: ForkMessage::Reply,
        }),
        "Browsers",
    )
    .unwrap()
    .header()
    .unwrap();
    let sent = format!(
        "{header}\n> | Setting | Choice |\n> | --- | --- |\n> | Links | Chrome |\n>\n> ```sh\n> \techo ok\n> ```"
    );
    let (view, win) = drawer_with(cx, json!([{"turn":2,"message":sent,"state":"done","answer":"Ok."}]));
    let words = "Setting\tChoice\nLinks\tChrome\n\n\techo ok";
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("turn-user-2")[1];
        assert_eq!(segment.display_text, words);
        assert_eq!(segment.layout.text(), "Setting Choice\nLinks Chrome\n\n\techo ok");
    });
    select_in(&view, win, "turn-user-2", words);
    win.update(|_, cx| view.update(cx, |v, cx| assert!(v.copy_text_selection(false, cx))));
    assert_eq!(
        win.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        words
    );
    select_in(&view, win, "turn-user-2", "Chrome");
    assert_eq!(quote_now(&view, win).extracted.plain, "Chrome");
}

#[gpui::test]
fn a_selection_starting_inside_a_sentence_keeps_its_first_characters(cx: &mut TestAppContext) {
    for words in ["- one", "## day", "2. another", "> seven", "| time | route |"] {
        let answer = format!("**Type** {words}");
        let first = json!({"turn":1,"message":"How?","state":"done","answer":answer});
        let (view, win) = drawer_with(cx, json!([first]));
        select_in(&view, win, "md-1", words);
        let quote = quote_now(&view, win);
        assert_eq!(quote.extracted.plain, words);
        let sent = sent_for(&quote);
        assert!(sent.ends_with(&format!("\n> {words}")));
        resume(
            &view,
            win,
            json!([first,{"turn":2,"message":sent,"state":"done","answer":"Thanks."}]),
        );
        assert_eq!(segment_text(&view, win, "turn-user-2", 1), format!("Type {words}"));
    }
}

#[gpui::test]
fn taking_words_from_a_persons_message_keeps_its_literal_bullets_and_hashes(cx: &mut TestAppContext) {
    let words = "## Options\n- one\n1. two\n| A | B |";
    let first = json!({"turn":1,"message":words,"state":"done","answer":"Ok."});
    let (view, win) = drawer_with(cx, json!([first]));
    select_between(&view, win, "turn-user-1", (0, 0), (3, "| A | B |".len()));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, words);
    let sent = sent_for(&quote);
    assert!(sent.ends_with("\n> ## Options\n> - one\n> 1. two\n> | A | B |"));
    resume(
        &view,
        win,
        json!([first,{"turn":2,"message":sent,"state":"done","answer":"Thanks."}]),
    );
    assert_eq!(segment_text(&view, win, "turn-user-2", 1), words);
}

#[gpui::test]
fn words_quoted_from_a_brief_read_as_the_brief_shows_them(cx: &mut TestAppContext) {
    let first = json!({"turn":1,"message":"Check the **worker** and `retry.py` for ~~old~~ limits.",
        "state":"done","answer":"Ok.","origin":"assignment"});
    let (view, win) = drawer_with(cx, json!([first]));
    click_drawer_control(&view, win, "brief:1");
    win.run_until_parked();
    select_in(&view, win, "assignment-1", "worker and retry.py");
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "worker and retry.py");
    let sent = sent_for(&quote);
    assert!(sent.ends_with("\n> **worker** and `retry.py`"), "{sent}");
    let second = json!({"turn":2,"message":sent,"state":"done","answer":"Thanks."});
    resume(&view, win, json!([first, second]));
    assert_eq!(
        segment_text(&view, win, "turn-user-2", 1),
        "Check the worker and retry.py for old limits."
    );
    select_in(&view, win, "assignment-1", "old");
    let later = quote_now(&view, win);
    let place = later.place.clone().unwrap();
    let again = sent_for(&later);
    resume(
        &view,
        win,
        json!([first, second, {"turn":3,"message":again,"state":"done","answer":"Ok."}]),
    );
    assert_eq!(
        segment_text(&view, win, "turn-user-3", 1),
        format!("{}old{}", place.shown_before(), place.shown_after())
    );
}

#[gpui::test]
fn a_quote_of_a_brief_reads_the_same_before_the_brief_is_loaded(cx: &mut TestAppContext) {
    let first =
        json!({"turn":1,"message":"Check the **worker** and `retry.py` for limits.","state":"done","answer":"Ok."});
    let (view, win) = drawer_with(cx, json!([first]));
    let child = |turns: serde_json::Value| {
        json!({"reply":"resumed","thread":THREAD,"turns":turns,
            "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"files-only"}})
    };
    deliver(&view, win, child(json!([first])));
    click_drawer_control(&view, win, "brief:1");
    win.run_until_parked();
    select_in(&view, win, "assignment-1", "worker and retry.py");
    let sent = sent_for(&quote_now(&view, win));
    assert!(sent.ends_with("\n> **worker** and `retry.py`"), "{sent}");
    let second = json!({"turn":2,"message":sent,"state":"done","answer":"Thanks."});
    for turns in [json!([first, second]), json!([second])] {
        deliver(&view, win, child(turns));
        win.run_until_parked();
        assert_eq!(
            segment_text(&view, win, "turn-user-2", 1),
            "Check the worker and retry.py for limits."
        );
    }
}

#[gpui::test]
fn repeated_quotes_keep_the_same_punctuation_as_the_first_selection(cx: &mut TestAppContext) {
    for (message, answer, start, words) in [
        ("**first**", "Ok.", "turn-user-1", "**first**"),
        ("[text](here)", "Ok.", "turn-user-1", "[text](here)"),
        ("What next?", "Try **first** here.", "md-1", "first"),
        ("What next?", "Here is `- one`", "md-1", "- one"),
    ] {
        let mut turns = vec![json!({"turn":1,"message":message,"state":"done","answer":answer})];
        let (view, win) = drawer_with(cx, json!(turns));
        select_in(&view, win, start, words);
        for turn in [2, 3, 4, 5, 6, 32] {
            let q = quote_now(&view, win);
            assert_eq!(q.extracted.plain, words);
            let sent = sent_for(&q);
            while turns.len() + 1 < turn {
                turns.push(json!({"turn":turns.len()+1,"message":"Other","state":"done","answer":"Other."}));
            }
            turns.push(json!({"turn":turn,"message":sent,"state":"done","answer":"OK."}));
            let scope = format!("turn-user-{turn}");
            if turn == 32 {
                let (again, last) = drawer_with(cx, json!(turns));
                let excerpt = segment_text(&again, last, &scope, 1);
                assert_eq!(excerpt, words, "{sent}");
                break;
            }
            resume(&view, win, json!(turns));
            let excerpt = segment_text(&view, win, &scope, 1);
            let place = q.place.as_ref().unwrap();
            assert_eq!(
                excerpt,
                format!("{}{words}{}", place.shown_before(), place.shown_after()),
                "{sent}"
            );
            select_in(&view, win, &scope, words);
        }
    }
}
#[gpui::test]
fn quoting_a_note_keeps_its_literal_punctuation_and_inline_code(cx: &mut TestAppContext) {
    let written = "Try **first** in `this` file.\nThen [text](here) or ~~later~~.";
    let words = "Try **first** in this file.\nThen [text](here) or ~~later~~.";
    let first = json!({"turn":1,"message":written,"state":"done","answer":"Ok."});
    let (view, win) = drawer_with(cx, json!([first]));
    select_between(
        &view,
        win,
        "turn-user-1",
        (0, 0),
        (1, words.lines().last().unwrap().len()),
    );
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, words);
    let sent = sent_for(&quote);
    assert_eq!(
        sent,
        format!(
            "{}\n> {}",
            quote.place.unwrap().header().unwrap(),
            written.replace('\n', "\n> ")
        )
    );
    resume(
        &view,
        win,
        json!([first,{"turn":2,"message":sent,"state":"done","answer":"Thanks."}]),
    );
    assert_eq!(segment_text(&view, win, "turn-user-2", 1), words);
    select_in(&view, win, "turn-user-2", words);
    let next = quote_now(&view, win);
    assert_eq!(next.extracted.plain, words);
}

#[gpui::test]
fn a_partial_table_quote_leaves_out_the_padding_for_unselected_cells(cx: &mut TestAppContext) {
    let first = json!({"turn":1,"message":"Options?","state":"done","answer":"| Day | Ferry |\n| --- | --- |\n| Tuesday | East |"});
    let (view, win) = drawer_with(cx, json!([first]));
    select_between(&view, win, "md-1", (2, 3), (1, 0));
    let quote = quote_now(&view, win);
    assert_eq!(quote.extracted.plain, "Ferry\nTue");
    let sent = sent_for(&quote);
    assert!(
        sent.ends_with("\n> |  | Ferry |\n> | --- | --- |\n> | Tue |  |"),
        "{sent}"
    );
    resume(
        &view,
        win,
        json!([first,{"turn":2,"message":sent,"state":"done","answer":"Thanks."}]),
    );
    select_in(&view, win, "turn-user-2", "Ferry\nTue");
    assert_eq!(quote_now(&view, win).extracted.plain, "Ferry\nTue");
}

#[gpui::test]
fn quoting_an_excerpt_again_keeps_literal_punctuation_in_the_original_note(cx: &mut TestAppContext) {
    for (written, words) in [
        ("**first**", "**first**"),
        (
            "Try **first** in `this` file. Then ~~later~~.",
            "Try **first** in this file. Then ~~later~~.",
        ),
        ("[plan](here)", "[plan](here)"),
    ] {
        let first = json!({"turn":1,"message":written,"state":"done","answer":"Ok."});
        let (view, win) = drawer_with(cx, json!([first]));
        select_in(&view, win, "turn-user-1", words);
        let sent = sent_for(&quote_now(&view, win));
        let second = json!({"turn":2,"message":sent,"state":"done","answer":"Thanks."});
        resume(&view, win, json!([first, second]));
        assert_eq!(segment_text(&view, win, "turn-user-2", 1), words);
        select_in(&view, win, "turn-user-2", words);
        let again = sent_for(&quote_now(&view, win));
        resume(
            &view,
            win,
            json!([first,second,{"turn":3,"message":again,"state":"done","answer":"Ok."}]),
        );
        assert_eq!(segment_text(&view, win, "turn-user-3", 1), words, "{again}");
    }
}

#[gpui::test]
fn quoting_part_of_an_excerpt_keeps_the_formatting_of_the_original_reply(cx: &mut TestAppContext) {
    let first = json!({"turn":1,"message":"How?","state":"done","answer":"Try **first** in this file."});
    let (view, win) = drawer_with(cx, json!([first]));
    select_in(&view, win, "md-1", "Try first in this file.");
    let sent = sent_for(&quote_now(&view, win));
    let second = json!({"turn":2,"message":sent,"state":"done","answer":"Thanks."});
    resume(&view, win, json!([first, second]));
    select_in(&view, win, "turn-user-2", "first");
    let later = quote_now(&view, win);
    assert_eq!(later.extracted.plain, "first");
    let again = sent_for(&later);
    assert!(again.ends_with("\n> **first**"), "{again}");
    resume(
        &view,
        win,
        json!([first,second,{"turn":3,"message":again,"state":"done","answer":"Ok."}]),
    );
    assert_eq!(
        segment_text(&view, win, "turn-user-3", 1),
        "Try first in this file.",
        "{again}"
    );
}

#[gpui::test]
fn a_quote_from_a_follow_up_sent_during_a_reply_keeps_the_persons_punctuation(cx: &mut TestAppContext) {
    let words = "## **First** or ~~last~~?";
    let first = json!({"turn":1,"message":"Check","state":"done","answer":"Ok.",
        "steered":[{"text":"One","at":0},{"text":words,"at":1}]});
    let (view, win) = drawer_with(cx, json!([first]));
    let scope = view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .find(|seg| seg.display_text == words)
            .unwrap()
            .scope
            .clone()
    });
    select_in(&view, win, &scope, words);
    let quote = quote_now(&view, win);
    assert_eq!(
        quote.place.as_ref().unwrap().point.unwrap().message,
        ForkMessage::Steer(1)
    );
    assert_eq!(quote.extracted.plain, words);
    let sent = sent_for(&quote);
    assert!(sent.ends_with(&format!("\n> {words}")));
    resume(
        &view,
        win,
        json!([first,{"turn":2,"message":sent,"state":"done","answer":"Thanks."}]),
    );
    assert_eq!(segment_text(&view, win, "turn-user-2", 1), words);
}
