use super::*;
use proptest::prelude::*;
use std::time::{Duration, Instant};

fn write_size(bytes: usize, thought: bool) -> u64 {
    let store = store_in_temp("stream-size");
    begin_thread(&store, "t", "Tell me");
    store.conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    let wal = store.path().with_extension("sqlite-wal");
    let before = wal.metadata().unwrap().len();
    let piece = "abcdefgh";
    for i in 0..bytes / piece.len() {
        if thought {
            store.append_thought("t", 1, Some("idea"), piece, 12).unwrap();
        } else {
            store.append_answer("t", 1, piece, 12).unwrap();
        }
        if i % 10 == 9 {
            store.save_text(None).unwrap();
        }
    }
    store.finish_turn("t", 1, &TurnState::Done, None, 13).unwrap();
    let written = wal.metadata().unwrap().len() - before;
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    let text = if thought { &turn.thoughts[0].text } else { &turn.answer };
    assert_eq!(text, &piece.repeat(bytes / piece.len()));
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM text_parts", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    discard(store);
    written
}

#[test]
fn four_times_the_answer_or_thought_writes_about_four_times_the_wal() {
    for thought in [false, true] {
        let short = write_size(8192, thought);
        let long = write_size(32768, thought);
        assert!(
            short > 0 && long <= 5 * short,
            "thought={thought} short={short} long={long}"
        );
        assert!(long < 8 * 1024 * 1024, "thought={thought} long={long}");
    }
}

#[test]
fn reading_a_live_reply_and_thought_skips_the_parts_of_other_turns() {
    let store = store_in_temp("stream-read");
    for thread in ["first", "other"] {
        begin_thread(&store, thread, "Tell me");
        store.append_answer(thread, 1, "My ", 11).unwrap();
        store.append_answer(thread, 1, thread, 12).unwrap();
        store.append_thought(thread, 1, Some("plan"), "Think ", 13).unwrap();
        store.append_thought(thread, 1, Some("plan"), thread, 14).unwrap();
        store.save_text(None).unwrap();
    }
    let check = |db: &Connection| {
        let mut read = db
            .prepare(
                "SELECT t.reply,h.body FROM live_turns t JOIN live_thoughts h USING(thread_id,turn_number)
             WHERE t.thread_id=?1 AND t.turn_number=1",
            )
            .unwrap();
        let words: (String, String) = read.query_row(["other"], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(words, ("My other".into(), "Think other".into()));
        assert_eq!(read.get_status(rusqlite::StatementStatus::FullscanStep), 0);
    };
    check(&store.conn);
    check(&connection::StoreConnection::reader(store.path()).unwrap());
    discard(store);
}

#[test]
fn new_pieces_do_not_postpone_a_save_and_only_the_last_short_batch_can_be_lost() {
    let store = store_in_temp("stream-deadline");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "One", 11).unwrap();
    store.append_answer("t", 1, " two", 12).unwrap();
    let remaining = store.text_wait().unwrap();
    let latest = Instant::now() + remaining;
    store.append_answer("t", 1, " three", 13).unwrap();
    let now = Instant::now();
    let wait = store.text_wait().unwrap();
    if !wait.is_zero() && now + wait > latest {
        let saved: String = store
            .conn
            .query_row("SELECT body FROM saved_text", [], |row| row.get(0))
            .unwrap();
        assert_eq!(saved, " two");
    }
    let burst = "é".repeat(4096);
    store.append_answer("t", 1, &burst, 14).unwrap();
    assert_eq!(store.text_wait(), None);
    store.append_answer("t", 1, " four", 15).unwrap();
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 16).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.state, TurnState::Interrupted);
    assert_eq!(turn.answer, format!("One two three{burst}"));
    discard(store);
}

fn act(store: &Store, id: &str) -> (u64, u64) {
    let (_, act) = store
        .upsert_act(
            &ActPatch {
                thread_id: "t",
                turn_number: 1,
                harness_call_id: id,
                is_new: true,
                kind: Some("read"),
                title: Some("Read"),
                state: Some(&ActState::Done),
                detail: None,
                replace_detail: false,
            },
            12,
        )
        .unwrap();
    (act.at.unwrap(), act.seq.unwrap())
}

fn check_stream(steps: Vec<(u8, &str, bool)>, stopped: bool) {
    let store = store_in_temp("stream-order");
    begin_thread(&store, "t", "Tell me");
    let mut answer = String::new();
    let mut thoughts = Vec::<(&str, String, u64, u64)>::new();
    let mut acts = vec![];
    let mut split = false;
    for (index, (kind, words, save)) in steps.into_iter().enumerate() {
        let at = answer.len() as u64;
        let seq = (thoughts.len() + acts.len()) as u64 + 1;
        match kind {
            0 => {
                let place = act(&store, &format!("call-{index}"));
                assert_eq!(place, (at, seq));
                assert_eq!(store.text_wait(), None);
                acts.push(place);
                split = true;
            }
            1 | 2 => {
                let key = if kind == 1 { "first" } else { "second" };
                let (_, offset, order, new) = store.append_thought("t", 1, Some(key), words, 12).unwrap();
                if let Some((_, body, start, first)) = thoughts.iter_mut().find(|item| item.0 == key) {
                    assert_eq!((offset, order, new), (*start, *first, false));
                    body.push_str(words);
                } else {
                    assert_eq!((offset, order, new), (at, seq, true));
                    thoughts.push((key, words.to_string(), at, seq));
                    split = true;
                }
            }
            _ => {
                let lead = if split && !answer.is_empty() && !answer.ends_with("\n\n") && !words.starts_with("\n\n") {
                    "\n\n"
                } else {
                    ""
                };
                assert_eq!(store.append_answer("t", 1, words, 12).unwrap(), lead);
                answer.push_str(lead);
                answer.push_str(words);
                split = false;
            }
        }
        if save {
            store.save_text(None).unwrap();
        }
        let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
        assert_eq!(turn.answer, answer);
        assert_eq!(turn.thoughts.len(), thoughts.len());
        for (seen, (_, body, offset, order)) in turn.thoughts.iter().zip(&thoughts) {
            assert_eq!((&seen.text, seen.at, seen.seq), (body, *offset, *order));
        }
        assert_eq!(
            turn.acts
                .iter()
                .map(|a| (a.at.unwrap(), a.seq.unwrap()))
                .collect::<Vec<_>>(),
            acts
        );
    }
    let before = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    let end = if stopped { TurnState::Stopped } else { TurnState::Done };
    store.finish_turn("t", 1, &end, None, 13).unwrap();
    let path = store.path().to_owned();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let after = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(after.state, end);
    assert_eq!(after.answer, before.answer);
    assert_eq!(after.thoughts, before.thoughts);
    discard(store);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn saving_between_any_two_pieces_keeps_the_same_words_breaks_and_byte_positions(
        steps in prop::collection::vec(
            (0..6u8, prop::sample::select(vec!["Ü", "\n", "\n\n", "日a", "word", "…\n\n"]), any::<bool>()),
            1..36,
        ),
        stopped in any::<bool>(),
    ) {
        check_stream(steps, stopped);
    }
}

#[test]
fn a_question_saves_the_complete_stream_and_a_failed_flush_can_be_retried_once() {
    let store = store_in_temp("stream-retry");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "One", 11).unwrap();
    store.append_answer("t", 1, " two", 12).unwrap();
    assert!(store.text_wait().is_some_and(|wait| wait <= Duration::from_millis(50)));
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    assert!(store.save_text(None).is_err());
    assert_eq!(store.get_thread("t").unwrap().unwrap().turns[0].answer, "One two");
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store
        .insert_request(
            &NewRequest {
                thread_id: "t",
                turn_number: 1,
                act: None,
                subagent: None,
                kind: "question",
                title: "Which one?",
                detail: None,
                path: None,
                answers: &[],
                questions: &[],
            },
            13,
        )
        .unwrap();
    assert_eq!(store.text_wait(), None);
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 14).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "One two");
    assert_eq!(turn.state, TurnState::Interrupted);
    assert_eq!(turn.requests[0].state, RequestState::Withdrawn);
    discard(store);
}

#[test]
fn a_steer_keeps_its_prefix_through_a_restart_even_when_another_stream_cannot_be_saved() {
    let store = store_in_temp("stream-steer");
    for thread in ["first", "other"] {
        begin_thread(&store, thread, "Tell me");
        store.append_answer(thread, 1, "See ", 11).unwrap();
    }
    store.append_answer("first", 1, "東京", 12).unwrap();
    store.append_answer("other", 1, "later", 12).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts
         WHEN NEW.turn_id=(SELECT id FROM turns WHERE thread_id='other')
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(store.save_text(None).is_err());
    store
        .insert_steer(NewSteer {
            thread_id: "first",
            turn_number: 1,
            text: "And Kyoto?",
            shares: None,
            images: None,
            documents: None,
            now: 13,
        })
        .unwrap();
    assert!(store.text_wait().is_some());
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 14).unwrap();
    let turn = store.get_thread("first").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "See 東京");
    assert_eq!(turn.steered[0].at, turn.answer.len() as u64);
    assert_eq!(store.get_thread("other").unwrap().unwrap().turns[0].answer, "See ");
    discard(store);
}

#[test]
fn rolling_back_an_act_restores_the_pending_words_and_their_deadline() {
    let store = store_in_temp("stream-rollback");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "Read", 11).unwrap();
    store.append_answer("t", 1, " it", 12).unwrap();
    let transaction = store.conn.unchecked_transaction().unwrap();
    assert_eq!(act(&store, "a"), (7, 1));
    transaction.rollback().unwrap();
    assert!(store.text_wait().is_some());
    assert_eq!(act(&store, "b"), (7, 1));
    assert_eq!(store.text_wait(), None);
    store.finish_turn("t", 1, &TurnState::Done, None, 13).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "Read it");
    assert_eq!(turn.acts.len(), 1);
    discard(store);
}

#[test]
fn a_full_batch_that_cannot_be_saved_stays_bounded_and_can_be_retried() {
    let store = store_in_temp("stream-full");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "One", 11).unwrap();
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let batch = "é".repeat(4096);
    store.append_answer("t", 1, &batch, 12).unwrap();
    assert!(store.save_due_text().unwrap().contains("full"));
    assert!(store.append_answer("t", 1, &batch, 13).is_err());
    assert_eq!(
        store.get_thread("t").unwrap().unwrap().turns[0].answer.len(),
        3 + batch.len()
    );
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.append_answer("t", 1, " two", 14).unwrap();
    store.finish_turn("t", 1, &TurnState::Done, None, 15).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, format!("One{batch} two"));
    discard(store);
}

#[test]
fn late_answer_and_thought_pieces_remain_with_the_ended_turn_after_reopen() {
    let store = store_in_temp("stream-late");
    begin_thread(&store, "t", "Tell me");
    store.append_thought("t", 1, Some("why"), "Where", 11).unwrap();
    store.append_answer("t", 1, "Again.", 12).unwrap();
    store.finish_turn("t", 1, &TurnState::Done, None, 13).unwrap();
    store.append_thought("t", 1, Some("why"), " next?", 14).unwrap();
    store.append_answer("t", 1, " Late.", 15).unwrap();
    let check = |store: &Store| {
        let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
        assert_eq!(turn.state, TurnState::Done);
        assert_eq!(turn.thoughts[0].text, "Where next?");
        assert_eq!(turn.answer, "Again. Late.");
        let count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM text_parts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    };
    check(&store);
    store.save_text(None).unwrap();
    check(&store);
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 16).unwrap();
    check(&store);
    discard(store);
}

#[test]
fn a_failed_save_for_one_stream_keeps_the_others_on_their_deadline() {
    let store = store_in_temp("stream-isolated");
    for thread in ["full", "small"] {
        begin_thread(&store, thread, "Tell me");
        store.append_answer(thread, 1, "Read", 11).unwrap();
    }
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts
             WHEN NEW.turn_id=(SELECT id FROM turns WHERE thread_id='full')
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    store.append_answer("full", 1, &"x".repeat(8192), 12).unwrap();
    assert!(store.save_due_text().unwrap().contains("full"));
    store.append_answer("small", 1, " it.", 13).unwrap();
    assert!(store.save_text(None).is_err());
    assert!(store.text_wait().is_some());
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 14).unwrap();
    assert_eq!(store.get_thread("small").unwrap().unwrap().turns[0].answer, "Read it.");
    assert_eq!(store.get_thread("full").unwrap().unwrap().turns[0].answer, "Read");
    discard(store);
}

#[test]
fn a_piece_arriving_at_a_failed_save_stays_in_the_available_batch_space() {
    let store = store_in_temp("stream-room");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "A", 11).unwrap();
    store.append_answer("t", 1, " b", 12).unwrap();
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    std::thread::sleep(store.text_wait().unwrap());
    store.append_answer("t", 1, " c", 13).unwrap();
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.append_answer("t", 1, " d", 14).unwrap();
    store.finish_turn("t", 1, &TurnState::Done, None, 15).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "A b c d");
    discard(store);
}

#[test]
fn a_blocked_stream_retries_slowly_without_delaying_new_words_elsewhere() {
    let store = store_in_temp("stream-retry-deadline");
    for thread in ["full", "small"] {
        begin_thread(&store, thread, "Tell me");
        store.append_answer(thread, 1, "Read", 11).unwrap();
    }
    store.append_answer("full", 1, " it", 12).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts
         WHEN NEW.turn_id=(SELECT id FROM turns WHERE thread_id='full')
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let started = Instant::now();
    assert!(store.save_text(None).is_err());
    assert!(store.text_wait().unwrap() + started.elapsed() >= Duration::from_millis(250));
    store.append_answer("small", 1, " aloud", 13).unwrap();
    assert!(store.text_wait().unwrap() <= Duration::from_millis(50));
    std::thread::sleep(store.text_wait().unwrap());
    assert!(store.save_due_text().is_none());
    let saved: String = store
        .conn
        .query_row(
            "SELECT s.body FROM saved_text s JOIN turns t ON t.id=s.turn_id WHERE t.thread_id='small'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, " aloud");
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.save_text(None).unwrap();
    discard(store);
}

#[test]
fn late_pieces_keep_byte_positions_breaks_and_thread_updates_atomic() {
    let store = store_in_temp("stream-late-break");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "Café", 11).unwrap();
    store.append_thought("t", 1, Some("why"), "Why", 12).unwrap();
    store.finish_turn("t", 1, &TurnState::Stopped, None, 13).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF updated_at ON threads BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert!(store.append_answer("t", 1, "lost", 14).is_err());
    assert!(store.append_thought("t", 1, Some("why"), " lost", 15).is_err());
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.append_thought("t", 1, Some("why"), " now?", 16).unwrap();
    assert_eq!(store.get_thread("t").unwrap().unwrap().updated, 16);
    assert_eq!(store.append_answer("t", 1, "東京", 17).unwrap(), "\n\n");
    let saved = store.get_thread("t").unwrap().unwrap();
    assert_eq!(saved.updated, 17);
    assert_eq!(saved.turns[0].thoughts[0].text, "Why now?");
    assert_eq!(saved.turns[0].answer, "Café\n\n東京");
    assert_eq!(act(&store, "late").0, saved.turns[0].answer.len() as u64);
    assert_eq!(store.text_wait(), None);
    discard(store);
}

#[test]
fn a_piece_larger_than_the_batch_limit_is_saved_whole_or_not_kept_in_memory() {
    let store = store_in_temp("stream-oversized");
    begin_thread(&store, "t", "Tell me");
    store.append_answer("t", 1, "One", 11).unwrap();
    store.append_answer("t", 1, " two", 12).unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts WHEN octet_length(NEW.text)>8192
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let large = "日".repeat(2731);
    assert!(store.append_answer("t", 1, &large, 13).is_err());
    assert_eq!(store.text_wait(), None);
    assert_eq!(store.get_thread("t").unwrap().unwrap().turns[0].answer, "One two");
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.append_answer("t", 1, &large, 14).unwrap();
    assert_eq!(store.text_wait(), None);
    store.finish_turn("t", 1, &TurnState::Done, None, 15).unwrap();
    assert_eq!(
        store.get_thread("t").unwrap().unwrap().turns[0].answer,
        format!("One two{large}")
    );
    discard(store);
}

#[test]
fn the_first_answer_saves_the_preceding_thought_before_a_restart() {
    let store = store_in_temp("stream-first-answer");
    begin_thread(&store, "t", "Tell me");
    store.append_thought("t", 1, Some("idea"), "Check", 11).unwrap();
    store.append_thought("t", 1, Some("idea"), " the menu.", 12).unwrap();
    store.append_answer("t", 1, "The café", 13).unwrap();
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 14).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "The café");
    assert_eq!(turn.thoughts[0].text, "Check the menu.");
    assert_eq!(turn.thoughts[0].at, 0);
    discard(store);
}

#[test]
fn an_unwritable_thought_does_not_block_the_first_answer_or_get_lost() {
    let store = store_in_temp("stream-first-answer-retry");
    begin_thread(&store, "t", "Tell me");
    store.append_thought("t", 1, Some("idea"), "Check", 11).unwrap();
    store.append_thought("t", 1, Some("idea"), " the menu.", 12).unwrap();
    store
        .conn
        .execute_batch("CREATE TEMP TRIGGER refuse BEFORE INSERT ON text_parts BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    store.append_answer("t", 1, "The café", 13).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "The café");
    assert_eq!(turn.thoughts[0].text, "Check the menu.");
    assert!(store.save_due_text().is_some());
    store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
    store.finish_turn("t", 1, &TurnState::Done, None, 14).unwrap();
    let path = store.path().to_owned();
    drop(store);
    let store = Store::open(&path, 15).unwrap();
    let turn = store.get_thread("t").unwrap().unwrap().turns.remove(0);
    assert_eq!(turn.answer, "The café");
    assert_eq!(turn.thoughts[0].text, "Check the menu.");
    discard(store);
}
