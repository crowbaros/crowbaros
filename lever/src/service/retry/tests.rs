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
        incomplete: false,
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
    fn retry_asks_first_exactly_when_the_turn_did_something_or_may_have(
        interrupted in any::<bool>(),
        answer in "[ \n]{0,3}|[a-z ]{1,20}",
        titles in prop::collection::vec(any::<String>(), 0..4),
        steers in 0..3usize,
        incomplete in any::<bool>(),
    ) {
        let state = if interrupted { TurnState::Interrupted } else { TurnState::Failed };
        let mut ended = turn(state, &answer, &titles, steers);
        ended.incomplete = incomplete;
        let asked = ask_first(&ended);
        let did_something = !titles.is_empty() || !answer.trim().is_empty() || steers > 0;
        prop_assert_eq!(asked.is_some(), interrupted || incomplete || did_something);
        if let Some(question) = asked {
            prop_assert_eq!(question.lines().count(), 1);
            prop_assert!(question.chars().count() <= 220, "{}", question);
            prop_assert_eq!(incomplete, question.contains("Lever could not save"));
            if let Some(first) = titles.first() {
                prop_assert!(question.contains(&named(first)));
            }
        }
    }
}
