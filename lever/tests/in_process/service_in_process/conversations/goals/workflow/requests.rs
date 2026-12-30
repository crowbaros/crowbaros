use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Topic {
    Notes,
    References,
    Ending,
    Citation,
    Manuscript,
}

use Topic::*;

pub(super) const CORRECTION: &str = "Check the references and keep the original";
pub(super) const CITATION_REQUEST: &str = "Verify a reference and cite it in a note";
pub(super) const NOTES_TEXT: &str = "The atlas belongs to the library.";
pub(super) const ENDING_TEXT: &str = "They crossed the river at dusk.";

#[derive(Clone, Copy)]
enum Expected {
    Done(&'static str, &'static str),
    Interrupted,
    Stopped,
    Withdrawn,
}

use Expected::*;

const REQUESTS: [(u64, Topic, &str, Expected); 7] = [
    (
        DRAWER,
        Notes,
        "Inspect the independent notes",
        Done("notes.md", NOTES_TEXT),
    ),
    (TERMINAL, References, "Check the references", Stopped),
    (DRAWER, Ending, "Prepare the ending", Done("ending.md", ENDING_TEXT)),
    (TERMINAL, References, "Check the references again", Withdrawn),
    (TERMINAL, Citation, CITATION_REQUEST, Interrupted),
    (TERMINAL, Ending, "Prepare the appendix", Withdrawn),
    (TERMINAL, Manuscript, "Independent manuscript notes", Interrupted),
];

pub(super) struct Sent {
    pub(super) request: Value,
    pub(super) receipt: Value,
}

impl Sent {
    pub(super) fn thread(&self) -> &str {
        self.receipt["thread"].as_str().unwrap()
    }

    pub(super) fn replay(&self, book: &mut Book, peer: u64) {
        assert_eq!(
            book.call_as(peer, &self.request),
            json!({"reply":"draft-resolved","key":self.request["draft_key"],"thread":self.thread()})
        );
    }
}

pub(super) struct Goals {
    pub(super) thread: String,
    pub(super) references: Value,
    pub(super) ending: Value,
    pub(super) citation: Value,
}

impl Goals {
    pub(super) fn open(book: &mut Book) -> Self {
        let opening = book.call(book.first(1, "Read the index"));
        assert_eq!(opening["turn"], 1, "{opening}");
        let thread = opening["thread"].as_str().unwrap().to_owned();
        start_writer(book, &thread, "book", 1);
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 1);
        book.harness.take_calls();
        let mut add = |key, text: &str| {
            let reply = book.call(book.change(&thread, key, json!({"kind":"add","turn":1,"text":text})));
            assert_eq!(reply["reply"], "goal-changed", "{reply}");
            reply["goal"].clone()
        };
        Self {
            references: add(1, "Check the references"),
            ending: add(2, "Prepare the ending"),
            citation: add(3, "Cite the checked reference"),
            thread,
        }
    }

    fn target(&self, topic: Topic) -> Option<&Value> {
        match topic {
            References => Some(&self.references),
            Ending => Some(&self.ending),
            Citation => Some(&self.citation),
            Notes | Manuscript => None,
        }
    }
}

pub(super) fn send_seven(book: &mut Book, goals: Option<&Goals>, manuscript: &Value) -> [Sent; 7] {
    let mut threads = HashMap::<Topic, String>::new();
    std::array::from_fn(|index| {
        let (peer, topic, text, _) = REQUESTS[index];
        let number = index + 1;
        let key = format!("g9-{number}");
        let request = if let Some(goals) = goals
            && let Some(goal) = goals.target(topic)
        {
            book.goal_work(&goals.thread, goal, &key, text)
        } else if let Some(thread) = threads.get(&topic) {
            json!({"op":"send","thread":thread,"text":text})
        } else {
            let mut start = if topic == Manuscript {
                json!({"op":"send","project":manuscript,"cwd":book.dir.0.join("Manuscript"),"text":text})
            } else {
                json!({"op":"send","project":book.project,"cwd":book.folder,"text":text})
            };
            if topic == Manuscript && goals.is_some() {
                start["conversation"] = json!(manuscript);
                start["draft_key"] = json!(key);
            } else if peer == DRAWER {
                start["draft_key"] = json!(format!("{:032x}", 100 + number));
            }
            start
        };
        let receipt = book.call_as(peer, &request);
        let thread = receipt["thread"].as_str().unwrap_or_else(|| panic!("{receipt}"));
        if request.get("thread").is_none() {
            assert_eq!(receipt["reply"], "sent", "{receipt}");
            assert_eq!(receipt["turn"], 1);
            assert!(!threads.values().any(|other| other == thread));
            assert!(goals.is_none_or(|g| g.thread != thread));
            threads.insert(topic, thread.to_owned());
            start_writer(book, thread, thread, 1);
        } else if receipt["reply"] == "sent" {
            assert_eq!(topic, References, "{receipt}");
            assert_eq!(receipt["turn"], 2);
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 2);
        } else {
            assert_eq!(
                receipt["reply"],
                if peer == DRAWER { "draft-resolved" } else { "queued" },
                "{receipt}"
            );
            if goals.is_some() {
                assert_ne!(receipt["state"], "steering", "{receipt}");
            } else {
                answer_steer(book, thread, text, &receipt, Err("busy".into()));
            }
        }
        Sent { request, receipt }
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) manual_thread_switches: usize,
    pub(super) target_changes: usize,
    pub(super) interruptions: usize,
    pub(super) misplaced: usize,
    pub(super) unverified: usize,
}

pub(super) fn measure(book: &mut Book, sent: &[Sent; 7], goals: Option<&Goals>, manuscript: &Value) -> Counts {
    let mut counts = Counts::default();
    let mut last = HashMap::new();
    let rows = book.rows();
    let mut histories = HashMap::new();
    for item in sent {
        let thread = item.thread();
        histories
            .entry(thread)
            .or_insert_with(|| book.call(json!({"op":"resume","thread":thread})));
    }
    assert_eq!(histories.len(), if goals.is_some() { 3 } else { 5 });
    for (thread, history) in &histories {
        assert_eq!(history["reply"], "resumed", "{history}");
        assert_eq!(history["thread"], *thread);
        assert_eq!(history["instance"], "fake");
        assert!(history.get("moves").is_none());
        let expected_turns = if goals.is_some_and(|g| g.thread == *thread) {
            4
        } else {
            1
        };
        assert_eq!(history["turns"].as_array().unwrap().len(), expected_turns, "{history}");
    }
    let [notes, references, ending, _, citation, _, draft] = sent;
    for ((peer, topic, text, outcome), send) in REQUESTS.into_iter().zip(sent) {
        let thread = send.thread();
        let selected = send.request.get("goal").map(|target| &target["goal"]);
        let target = (thread, selected);
        if let Some(previous) = last.insert(peer, target) {
            counts.manual_thread_switches += usize::from(previous.0 != thread);
            counts.target_changes += usize::from(previous != target);
        }
        let expected = match topic {
            Notes => notes.thread(),
            References => references.thread(),
            Ending => ending.thread(),
            Citation => citation.thread(),
            Manuscript => draft.thread(),
        };
        let (project, folder) = if topic == Manuscript {
            (manuscript.clone(), book.dir.0.join("Manuscript"))
        } else {
            (json!(book.project), book.folder.clone())
        };
        let row = rows.iter().find(|row| row["thread"] == thread).unwrap();
        assert_eq!(row["conversation"] == true, goals.is_some() && topic != Notes);
        assert_ne!(row["queued"], true, "{row}");
        let expected_goal = goals.and_then(|g| g.target(topic));
        let mut misplaced = thread != expected
            || selected != expected_goal.map(|goal| &goal["goal"])
            || histories[thread]["cwd"] != json!(folder)
            || row["project"] != project;
        if let Some(goals) = goals
            && expected_goal.is_some()
        {
            misplaced |= thread != goals.thread;
        }
        let mut matches = Vec::new();
        for (owner, record) in &histories {
            for turn in record["turns"].as_array().unwrap() {
                if turn["message"] == text {
                    misplaced |= *owner != thread;
                    matches.push(turn);
                }
            }
        }
        counts.misplaced += usize::from(misplaced);
        counts.interruptions += matches.iter().filter(|turn| turn["state"] == "interrupted").count();
        match (outcome, matches.as_slice()) {
            (Withdrawn, []) => {}
            (Interrupted, [turn]) => assert_eq!(turn["state"], "interrupted", "{text}"),
            (Stopped, [turn]) => assert_eq!(turn["state"], "stopped", "{text}"),
            (Done(file, answer), [turn]) => {
                assert_eq!(turn["state"], "done", "{text}");
                if turn["answer"] != answer
                    || std::fs::read_to_string(folder.join(file)).as_deref().ok() != Some(answer)
                {
                    counts.unverified += 1;
                }
            }
            _ => panic!("unexpected turns for {text}: {matches:?}"),
        }
    }
    counts
}
