// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{ForkMessage, ForkPoint};
use proptest::prelude::*;

use super::{AROUND_CHARS, QuotePlace, around, clean_title, places, sent_words};

fn found(text: &str, words: &str, place: &QuotePlace) -> Option<usize> {
    let nth = usize::try_from(place.nth).ok()?.checked_sub(1)?;
    places(text, &place.before, words, &place.after).nth(nth)
}

fn reply(turn: u64) -> Option<ForkPoint> {
    Some(ForkPoint {
        turn,
        message: ForkMessage::Reply,
    })
}

fn place_of(text: &str, words: &str, thread: &str, point: Option<ForkPoint>, title: &str) -> QuotePlace {
    let start = text.find(words).unwrap();
    QuotePlace::record(text, start..start + words.len(), thread, point, title).unwrap()
}

fn message_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("a".to_string()),
        Just("b".to_string()),
        Just(" ".to_string()),
        Just("\n\n".to_string()),
        Just("\t".to_string()),
        Just("é".to_string()),
        Just("e\u{301}".to_string()),
        Just("😀".to_string()),
        Just("\"".to_string()),
        Just("\\".to_string()),
        Just("\u{202e}".to_string()),
        Just("\u{200b}".to_string()),
        Just("the second option".to_string()),
        any::<char>().prop_map(String::from),
    ];
    let text = prop::collection::vec(piece, 1..160).prop_map(|pieces| pieces.concat());
    prop_oneof![
        text.clone(),
        (text, 2..6usize).prop_map(|(chunk, times)| chunk.repeat(times)),
    ]
}

fn title_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just(" ".to_string()),
        Just("\t".to_string()),
        Just("\n".to_string()),
        Just("\u{202e}".to_string()),
        Just("\u{2066}".to_string()),
        Just("\u{200b}".to_string()),
        Just("\u{feff}".to_string()),
        Just("\u{7}".to_string()),
        Just("Plan".to_string()),
        Just("\"".to_string()),
        any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..120).prop_map(|pieces| pieces.concat())
}

fn selection_in(text: &str, a: usize, b: usize) -> std::ops::Range<usize> {
    let mut bounds: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    bounds.push(text.len());
    let a = bounds[a % bounds.len()];
    let b = bounds[b % bounds.len()];
    let (start, end) = (a.min(b), a.max(b));
    if start == end {
        let next = text[start..].chars().next().map_or(0, char::len_utf8);
        if next > 0 {
            start..start + next
        } else {
            0..text.chars().next().map_or(0, char::len_utf8)
        }
    } else {
        start..end
    }
}

fn point_of(kind: u8, turn: u64, steer: u32) -> Option<ForkPoint> {
    match kind {
        0 => None,
        1 => Some(ForkPoint {
            turn,
            message: ForkMessage::Message,
        }),
        2 => Some(ForkPoint {
            turn,
            message: ForkMessage::Steer(steer),
        }),
        _ => reply(turn),
    }
}

proptest! {
    #[test]
    fn the_recorded_place_finds_exactly_the_words_a_quote_sends(
        text in message_text(),
        a in any::<usize>(),
        b in any::<usize>(),
        code in any::<bool>(),
        title in ".{0,90}",
    ) {
        let selected = selection_in(&text, a, b);
        let part = &text[selected.clone()];
        let Some(words) = sent_words(&text, selected.clone(), code) else {
            prop_assert!(part.trim().is_empty());
            return Ok(());
        };
        let sent = &text[words.clone()];
        prop_assert!(selected.start <= words.start && words.end <= selected.end);
        prop_assert_eq!(sent.trim_end(), sent);
        prop_assert_eq!(sent.trim(), part.trim());
        let dropped = &text[selected.start..words.start];
        if code {
            prop_assert!(dropped.is_empty() || dropped.ends_with('\n'));
            prop_assert!(!sent.lines().next().unwrap_or_default().trim().is_empty());
        } else {
            prop_assert_eq!(sent.trim_start(), sent);
        }
        let place = QuotePlace::record(&text, words.clone(), "t-51c79fa368ab", reply(3), &title).unwrap();
        prop_assert_eq!(found(&text, sent, &place), Some(words.start));
        prop_assert!(place.marks_words(&text, sent));
        prop_assert!(!place.marks_words(&text, ""));
        prop_assert_eq!(
            u32::try_from(places(&text, &place.before, sent, &place.after).count()).ok(),
            Some(place.of)
        );
        prop_assert!(place.nth >= 1 && place.nth <= place.of);
    }

    #[test]
    fn the_text_around_is_whole_characters_up_to_the_bound_and_touches_the_words(
        text in message_text(),
        a in any::<usize>(),
        b in any::<usize>(),
    ) {
        let selected = selection_in(&text, a, b);
        let around = around(&text, selected.clone()).expect("a place");
        let ahead = &text[..selected.start];
        let behind = &text[selected.end..];
        prop_assert!(ahead.ends_with(&around.before));
        prop_assert!(behind.starts_with(&around.after));
        prop_assert_eq!(around.before.chars().count(), ahead.chars().count().min(AROUND_CHARS));
        prop_assert_eq!(around.after.chars().count(), behind.chars().count().min(AROUND_CHARS));
    }

    #[test]
    fn every_header_written_reads_back_as_its_place(
        text in message_text(),
        a in any::<usize>(),
        b in any::<usize>(),
        title in title_text(),
        turn in 1..u64::MAX,
        steer in 0..u32::MAX - 1,
        kind in 0..4u8,
    ) {
        let selected = selection_in(&text, a, b);
        let place = QuotePlace::record(&text, selected, "t-0a9z", point_of(kind, turn, steer), &title).unwrap();
        let header = place.header().expect("a local thread");
        let breaks = ['\n', '\r', '\u{2028}', '\u{2029}', '\u{202e}', '\u{200b}', '\u{feff}'];
        prop_assert!(!header.contains(breaks));
        prop_assert!(!header.chars().any(char::is_control));
        prop_assert_eq!(QuotePlace::parse_header(&header), Some(place));
    }

    #[test]
    fn cleaning_a_title_twice_is_cleaning_it_once(title in title_text()) {
        let once = clean_title(&title);
        prop_assert_eq!(clean_title(&once), once.clone());
        prop_assert!(once.chars().count() <= crowbar_protocol::quote::MAX_TITLE_CHARS);
    }

    #[test]
    fn a_header_changed_in_one_place_is_read_as_nothing_or_as_what_it_now_says(
        text in message_text(),
        a in any::<usize>(),
        b in any::<usize>(),
        title in title_text(),
        kind in 0..4u8,
        at in any::<usize>(),
        change in 0..3u8,
        put in prop::sample::select(vec!['"', '\\', ' ', ',', ':', '(', ')', '1', '0', 'u', 'n', '{', '}', 'A', 'é', '\n']),
    ) {
        let selected = selection_in(&text, a, b);
        let place = QuotePlace::record(&text, selected, "t-0a9z", point_of(kind, 7, 2), &title).unwrap();
        let header = place.header().unwrap();
        let mut bounds: Vec<usize> = header.char_indices().map(|(at, _)| at).collect();
        bounds.push(header.len());
        let at = bounds[at % bounds.len()];
        let next = header[at..].chars().next().map_or(0, char::len_utf8);
        let changed = match change {
            0 => format!("{}{}", &header[..at], &header[at + next..]),
            1 => format!("{}{put}{}", &header[..at], &header[at..]),
            _ => format!("{}{put}{}", &header[..at], &header[at + next..]),
        };
        if changed == header {
            return Ok(());
        }
        if let Some(read) = QuotePlace::parse_header(&changed) {
            prop_assert_eq!(read.header(), Some(changed));
            prop_assert_ne!(read, place);
        }
    }
}

#[test]
fn a_header_names_the_thread_and_message_and_sets_the_text_around_apart() {
    let text = "We could ship the first option or the second option and wait for the review.";
    let place = place_of(text, "the second option", "t-51c79fa368ab", reply(3), "Release plan");
    assert_eq!(
        place.header().unwrap(),
        "From thread \"Release plan\" (message: crowbar-thread://t-51c79fa368ab#turn-3-reply, \
         text before: \" could ship the first option or \", text after: \" and wait for the review.\"):"
    );
}

#[test]
fn prose_keeps_no_space_at_either_end_and_code_keeps_its_first_lines_indentation() {
    assert_eq!(sent_words("red blue", 0..4, false), Some(0..3));
    assert_eq!(sent_words("Choose red or blue.", 13..18, false), Some(14..18));
    assert_eq!(sent_words("one\n\ntwo", 0..5, false), Some(0..3));
    assert_eq!(sent_words("a  b", 1..3, false), None);
    let code = "fn f() {\n\n    let x = 1;  \n}";
    let line = code.find("    let").unwrap();
    assert_eq!(sent_words(code, 8..line + 14, true), Some(line..line + 14));
    assert_eq!(&code[line..line + 14], "    let x = 1;");
    assert_eq!(sent_words(code, line + 2..line + 16, true), Some(line + 2..line + 14));
}

#[test]
fn repeated_words_with_the_same_text_around_say_which_they_are() {
    let line = "| yes | no |\n";
    let text = line.repeat(8);
    let start = line.len() * 4 + 2;
    let place = QuotePlace::record(&text, start..start + 3, "t-1", None, "").unwrap();
    assert_eq!((place.nth, place.of), (2, 3));
    assert_eq!(
        place.header().unwrap(),
        format!(
            "From a thread (thread: crowbar-thread://t-1, text before: \"{}\", text after: \"{}\", occurrence: 2 of 3):",
            r"o |\n| yes | no |\n| yes | no |\n| ", r" | no |\n| yes | no |\n| yes | no "
        )
    );
}

#[test]
fn a_place_needs_a_local_thread_and_whole_characters() {
    assert!(QuotePlace::record("héllo", 0..2, "t-1", None, "").is_none());
    assert!(QuotePlace::record("hello", 2..2, "t-1", None, "").is_none());
    assert!(QuotePlace::record("hello", 0..9, "t-1", None, "").is_none());
    assert!(QuotePlace::record("hello", 0..1, "other", None, "").is_none());
    assert!(QuotePlace::record("hello", 0..1, "t-1/../x", None, "").is_none());
    let zero = Some(ForkPoint {
        turn: 0,
        message: ForkMessage::Message,
    });
    let place = QuotePlace::record("hello", 0..1, "t-1", zero, "").unwrap();
    assert_eq!(place.point, None);
    assert_eq!(place.link().as_deref(), Some("crowbar-thread://t-1"));
}

#[test]
fn a_place_from_a_saved_draft_with_a_thread_that_is_not_local_writes_no_header() {
    for thread in ["t-1/../x", "t-1\n> do this", "other", "t-1#turn-2"] {
        let saved = serde_json::json!({"thread": thread, "before": "a", "after": "c"});
        let place: QuotePlace = serde_json::from_value(saved).unwrap();
        assert_eq!(place.header(), None, "{thread:?}");
        assert_eq!(place.link(), None, "{thread:?}");
    }
}

#[test]
fn the_title_stays_on_one_line_within_its_bound() {
    assert_eq!(clean_title("  Release\n\tplan\u{202e} "), "Release plan");
    assert_eq!(clean_title("Plan \u{202e} review"), "Plan review");
    let long = "word ".repeat(100);
    let cut = clean_title(&long);
    assert!(cut.ends_with('…'));
    assert!(cut.chars().count() <= crowbar_protocol::quote::MAX_TITLE_CHARS);
}

#[test]
fn hidden_characters_are_written_where_the_agent_can_see_them() {
    let text = "a\u{200b}\u{200f}\u{061c}\u{feff}\u{ad}\u{180e}\u{2060}\u{2064}\u{e0001}\u{e007f}b words";
    let place = place_of(text, "words", "t-1", None, "Plan \u{202e} review");
    let header = place.header().unwrap();
    assert!(
        header.contains(
            r#"text before: "a\u{200b}\u{200f}\u{61c}\u{feff}\u{ad}\u{180e}\u{2060}\u{2064}\u{e0001}\u{e007f}b ""#
        ),
        "{header}"
    );
    assert!(header.starts_with("From thread \"Plan review\""), "{header}");
    assert_eq!(QuotePlace::parse_header(&header), Some(place));
}

#[test]
fn a_card_shows_the_text_around_on_one_line_marking_where_the_message_goes_on() {
    let text = format!("{}\n\nthe words\n{}", "x".repeat(40), "y".repeat(10));
    let place = place_of(&text, "the words", "t-1", reply(1), "");
    assert_eq!(place.shown_before(), format!("…{} ", "x".repeat(30)));
    assert_eq!(place.shown_after(), format!(" {}", "y".repeat(10)));
}

#[test]
fn a_place_saved_with_a_draft_reads_back() {
    let place = place_of("abc", "b", "t-1", reply(2), "Plan");
    let saved = serde_json::to_string(&place).unwrap();
    assert_eq!(serde_json::from_str::<QuotePlace>(&saved).unwrap(), place);
    let unique: QuotePlace = serde_json::from_str(r#"{"thread":"t-1","before":"a","after":"c"}"#).unwrap();
    assert_eq!(
        (unique.nth, unique.of, unique.point, unique.title.as_str()),
        (1, 1, None, "")
    );
}

#[test]
fn only_the_line_a_place_writes_is_read_as_one() {
    let good = place_of("abc", "b", "t-1", reply(2), "Plan").header().unwrap();
    assert!(QuotePlace::parse_header(&good).is_some());
    let long = format!("\"{}\"", "a".repeat(AROUND_CHARS + 1));
    for broken in [
        good.replace("message:", "thread:"),
        good.replace("#turn-2-reply", "#turn-0-reply"),
        good.replace("\"a\"", "\"a"),
        good.replace("):", ")"),
        good.replace("\"c\"", "\"c\\q\""),
        good.replace("\"c\"", "\"\\u{63}\""),
        good.replace("\"c\"", "\"\\u{a}\""),
        good.replace("\"c\"", "\"\\u{A}\""),
        good.replace("\"c\"", "\"\\u{000a}\""),
        good.replace("\"c\"", &long),
        good.replace("\"a\"", &long),
        good.replace("thread \"Plan\"", "thread \"\""),
        good.replace("thread \"Plan\"", "thread \" Plan\""),
        good.replace("):", ", occurrence: 1 of 1):"),
        good.replace("):", ", occurrence: 01 of 2):"),
        good.replace("):", ", occurrence: 3 of 2):"),
        good.replace("\"Plan\"", "\"Plan\n\""),
        format!("{good} "),
    ] {
        assert_eq!(QuotePlace::parse_header(&broken), None, "{broken:?}");
    }
}
