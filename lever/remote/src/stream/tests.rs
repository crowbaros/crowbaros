// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::remote::{decode, lever::Project};
use proptest::prelude::*;

fn empty() -> Snapshot {
    Snapshot {
        projects: Vec::new(),
        threads: Vec::new(),
        turns: Vec::new(),
    }
}

fn update(name: String) -> Event {
    Event::Projects {
        projects: vec![Project { id: "p".into(), name }],
    }
}

proptest! {
    #[test]
    fn any_retained_cursor_yields_exactly_the_suffix(values in prop::collection::vec(any::<u16>(), 0..80), skip in 0..80usize) {
        let mut stream = Stream::new().unwrap();
        stream.reset(empty()).unwrap();
        let feed = stream.feed();
        let mut position = stream.cursor();
        for (i, value) in values.iter().enumerate() {
            stream.publish(update(value.to_string())).unwrap();
            if i < skip {
                position = stream.cursor();
            }
        }
        for value in values.iter().skip(skip) {
            let (cursor, json) = feed.next(Some(&position), Features::ALL).unwrap();
            prop_assert!(cursor.follows(&position));
            prop_assert_eq!(decode::<Frame>(json.as_bytes()).unwrap(), Frame::Event {
                cursor: cursor.clone(), event: update(value.to_string())
            });
            position = cursor;
        }
        prop_assert_eq!(position.clone(), stream.cursor());
        prop_assert!(feed.next(Some(&position), Features::ALL).is_none());
    }
}

#[test]
fn a_gap_a_future_cursor_or_a_restart_replaces_the_whole_view() {
    let mut stream = Stream::new().unwrap();
    let feed = stream.feed();
    let one = feed.subscribe();
    let two = feed.subscribe();
    assert!(feed.next(None, Features::ALL).is_none());
    stream.reset(empty()).unwrap();
    let start = stream.cursor();
    for n in 0..=EVENTS {
        stream.publish(update(n.to_string())).unwrap();
    }
    for listener in [one, two] {
        assert!(listener.try_recv().is_ok());
        assert!(listener.try_recv().is_err());
    }
    assert_eq!(
        feed.next(Some(&start.next().unwrap()), Features::ALL).unwrap().0,
        start.next().unwrap().next().unwrap()
    );
    for cursor in [None, Some(start), stream.cursor().next()] {
        let (end, json) = feed.next(cursor.as_ref(), Features::ALL).unwrap();
        let Frame::Resync { cursor, snapshot } = decode(json.as_bytes()).unwrap() else {
            panic!()
        };
        assert_eq!(cursor, end);
        assert_eq!(snapshot.projects[0].name, EVENTS.to_string());
    }
    let last = stream.cursor();
    stream.offline();
    assert!(feed.next(None, Features::ALL).is_none());
    stream.reset(empty()).unwrap();
    let (end, json) = feed.next(Some(&last), Features::ALL).unwrap();
    assert_eq!(end.is_after(&last), None);
    assert_eq!(
        decode::<Frame>(json.as_bytes()).unwrap(),
        Frame::Resync {
            cursor: end,
            snapshot: empty()
        }
    );
}

#[test]
fn oversized_deltas_do_not_escape_the_byte_budget() {
    let mut stream = Stream::new().unwrap();
    stream.reset(empty()).unwrap();
    let cursor = stream.cursor();
    stream.publish(update("x".repeat(BYTES))).unwrap();
    let history = stream.0.history();
    assert_eq!(history.bytes, 0);
    assert!(history.events.is_empty());
    assert!(history.cursor.follows(&cursor));
    assert_eq!(history.snapshot.projects[0].name.len(), BYTES);
}
