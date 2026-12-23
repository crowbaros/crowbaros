use super::*;
use crate::store::{ActRecord, SteerRecord};
use crowbar_protocol::lever::ActState;
use proptest::prelude::*;

fn turn(state: TurnState, answer: &str, titles: &[String], steers: usize) -> TurnRecord {
    TurnRecord {
        turn: 1,
        changes: None,
        message: "Find the backup".into(),
        context: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        answer: answer.into(),
        videos: Vec::new(),
        state,
        error: None,
        failure: None,
        mode: None,
        origin: None,
        started: 1,
        ended: Some(2),
        acts: titles
            .iter()
            .map(|title| ActRecord {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "act".into(),
                kind: "execute".into(),
                title: title.clone(),
                state: ActState::Done,
                detail: None,
                at: None,
                seq: None,
            })
            .collect(),
        thoughts: Vec::new(),
        compactions: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        notes: Vec::new(),
        subagents: Vec::new(),
        tasks: Vec::new(),
        steered: vec![
            SteerRecord {
                text: "Look in the attic".into(),
                context: None,
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                at: 0,
                seq: None,
                created_at: None,
            };
            steers
        ],
        queued: Vec::new(),
    }
}

proptest! {
    #[test]
    fn retry_asks_first_exactly_when_the_turn_did_something_or_was_cut_off(
        interrupted in any::<bool>(),
        answer in "[ \n]{0,3}|[a-z ]{1,20}",
        titles in prop::collection::vec(any::<String>(), 0..4),
        steers in 0..3usize,
    ) {
        let state = if interrupted { TurnState::Interrupted } else { TurnState::Failed };
        let asked = ask_first(&turn(state, &answer, &titles, steers));
        let did_something = !titles.is_empty() || !answer.trim().is_empty() || steers > 0;
        prop_assert_eq!(asked.is_some(), interrupted || did_something);
        if let Some(question) = asked {
            prop_assert_eq!(question.lines().count(), 1);
            prop_assert!(question.chars().count() <= 200, "{}", question);
            if let Some(first) = titles.first() {
                prop_assert!(question.contains(&named(first)));
            }
        }
    }
}
