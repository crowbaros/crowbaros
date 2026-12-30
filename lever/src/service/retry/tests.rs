use super::*;
use crate::store::{ActRecord, RequestRecord, SteerRecord, SubagentRecord};
use crowbar_protocol::lever::{ActState, ChangeSummary, RequestState, SubagentState};
use proptest::prelude::*;

fn turn(state: TurnState, answer: &str, titles: &[String], steers: usize) -> TurnRecord {
    TurnRecord {
        turn: 1,
        changes: None,
        message: "Find the backup".into(),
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
        sender: None,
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
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                at: 0,
                seq: 1,
                created_at: 0,
                sender: None,
            };
            steers
        ],
        queued: Vec::new(),
    }
}

fn request(state: RequestState) -> RequestRecord {
    RequestRecord {
        id: "r-1".into(),
        act: None,
        subagent: None,
        kind: "other".into(),
        title: "Move to a project".into(),
        detail: None,
        path: None,
        answers: Vec::new(),
        questions: Vec::new(),
        secret: None,
        choice: None,
        note: None,
        state,
        answer: None,
    }
}

fn subagent(title: &str) -> SubagentRecord {
    SubagentRecord {
        parent: None,
        controls: None,
        id: "sub-1".into(),
        title: title.into(),
        state: SubagentState::Done,
        error: None,
        started: 1,
        ended: Some(2),
        at: None,
        seq: None,
        messages: Vec::new(),
        acts: Vec::new(),
    }
}

fn task(title: &str) -> crowbar_protocol::lever::TaskSummary {
    serde_json::from_value(serde_json::json!({
        "access":"commands","mode":"read-only+never","id":"task-1","group":"g-1","purpose":title,"turn":1,"position":0,"state":"done",
        "instance":"work","model":"m","started":1
    }))
    .unwrap()
}

fn seldom<T: std::fmt::Debug + Default + Clone + 'static>(
    part: impl Strategy<Value = T> + 'static,
) -> impl Strategy<Value = T> {
    prop_oneof![6 => Just(T::default()), 1 => part]
}

prop_compose! {
    fn ended_turn()(
        interrupted in seldom(any::<bool>()),
        answer in seldom("[ \n]{0,3}|[a-z ]{1,20}"),
        titles in seldom(prop::collection::vec(any::<String>(), 1..4)),
        steers in seldom(1..3usize),
        incomplete in seldom(any::<bool>()),
        requests in seldom(prop::collection::vec(
            prop::sample::select(vec!["waiting", "withdrawn", "answered", "a-later-state"]),
            1..3,
        )),
        changes in seldom(prop::option::of((0..3u32, any::<bool>()))),
        helper in seldom(any::<bool>()),
        assigned in seldom(any::<bool>()),
    ) -> TurnRecord {
        let state = if interrupted { TurnState::Interrupted } else { TurnState::Failed };
        let mut ended = turn(state, &answer, &titles, steers);
        ended.incomplete = incomplete;
        ended.requests = requests.into_iter().map(|state| request(RequestState::from(state))).collect();
        ended.changes = changes.map(|(files, incomplete)| ChangeSummary { files, incomplete, with_others: 0 });
        ended.subagents.extend(helper.then(|| subagent("Search")));
        ended.tasks.extend(assigned.then(|| task("Check it")));
        ended
    }
}

proptest! {
    #[test]
    fn retry_goes_without_a_question_exactly_when_the_record_shows_that_nothing_ran(ended in ended_turn()) {
        let nothing_ran = ended.state == TurnState::Failed
            && !ended.incomplete
            && ended.acts.is_empty()
            && ended.subagents.is_empty()
            && ended.tasks.is_empty()
            && ended.steered.is_empty()
            && ended.answer.trim().is_empty()
            && ended
                .requests
                .iter()
                .all(|request| matches!(request.state, RequestState::Waiting | RequestState::Withdrawn));
        let changes = ended.changes.unwrap_or(ChangeSummary { files: 0, incomplete: false, with_others: 0 });
        let unchanged = changes.files == 0 && !changes.incomplete;
        let asked = ask_first(&ended, false);
        prop_assert_eq!(asked.is_none(), nothing_ran && unchanged);
        prop_assert_eq!(ask_first(&ended, true).is_none(), nothing_ran, "a comparison under way is not in the record");
        if let Some(question) = asked {
            prop_assert_eq!(question.lines().count(), 1);
            prop_assert!(question.chars().count() <= 220, "{}", question);
            if let Some(first) = ended.acts.first() {
                prop_assert!(question.contains(&named(&first.title)));
                prop_assert_eq!(
                    ended.incomplete || changes.incomplete,
                    question.contains("missing from its record")
                );
            }
        }
    }
}
