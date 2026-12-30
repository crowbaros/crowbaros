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

const REQUESTS: [(u64, Topic, &str); 7] = [
    (DRAWER, Notes, "Inspect the independent notes"),
    (TERMINAL, References, "Check the references"),
    (DRAWER, Ending, "Prepare the ending"),
    (TERMINAL, References, "Check the references again"),
    (TERMINAL, Citation, CITATION_REQUEST),
    (TERMINAL, Ending, "Prepare the appendix"),
    (TERMINAL, Manuscript, "Independent manuscript notes"),
];

pub(super) struct Send {
    pub(super) request: Value,
    pub(super) receipt: Value,
}

impl Send {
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
    citation: Value,
}

impl Goals {
    pub(super) fn open(book: &mut Book) -> Self {
        let thread = book.idle();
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

pub(super) fn send_seven(book: &mut Book, goals: Option<&Goals>, manuscript: &Value) -> [Send; 7] {
    let mut threads = HashMap::<Topic, String>::new();
    let mut number = 0;
    book.harness.set_decline_steer(true);
    let sent = REQUESTS.map(|(peer, topic, text)| {
        number += 1;
        let key = format!("g9-{number}");
        let request = if let Some((goals, goal)) = goals.and_then(|g| g.target(topic).map(|goal| (g, goal))) {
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
                start["conversation"] = manuscript.clone();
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
            drive_init_and_session(&mut book.svc, &book.harness, &mut book.log, thread, thread, "ask-first");
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 1);
        } else if receipt["reply"] == "sent" {
            assert_eq!(number, 2, "{receipt}");
            assert_eq!(receipt["turn"], 2);
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 2);
        } else {
            assert_eq!(
                receipt["reply"],
                if peer == DRAWER { "draft-resolved" } else { "queued" },
                "{receipt}"
            );
            assert_ne!(receipt["state"], "steering", "{receipt}");
        }
        Send { request, receipt }
    });
    book.harness.set_decline_steer(false);
    sent
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) manual_switches: usize,
    pub(super) interruptions: usize,
    pub(super) misplaced: usize,
    pub(super) unverified: usize,
}

pub(super) fn measure(book: &mut Book, sent: &[Send; 7], goals: Option<&Goals>, manuscript: &Value) -> Counts {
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
    let [notes, references, ending, _, citation, _, draft] = sent;
    let mut completed = 0;
    for (index, ((peer, topic, text), send)) in REQUESTS.into_iter().zip(sent).enumerate() {
        let thread = send.thread();
        if last.insert(peer, thread).is_some_and(|prior| prior != thread) {
            counts.manual_switches += 1;
        }
        let expected = match topic {
            Notes => notes.thread(),
            References => references.thread(),
            Ending => ending.thread(),
            Citation => citation.thread(),
            Manuscript => draft.thread(),
        };
        let history = &histories[thread];
        let (project, folder) = if topic == Manuscript {
            (manuscript.clone(), book.dir.0.join("Manuscript"))
        } else {
            (json!(book.project), book.folder.clone())
        };
        let row = rows.iter().find(|row| row["thread"] == thread).unwrap();
        assert_eq!(row["conversation"] == true, goals.is_some() && topic != Notes);
        assert_eq!(history["instance"], "fake");
        assert!(history.get("moves").is_none());
        let mut misplaced = thread != expected || history["cwd"] != json!(folder) || row["project"] != project;
        if let Some(goals) = goals
            && goals.target(topic).is_some()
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
        if matches!(index, 3 | 5) {
            assert!(matches.is_empty(), "{text}");
            continue;
        }
        assert_eq!(matches.len(), 1, "{text}");
        let turn = matches[0];
        let expected_state = match topic {
            Notes | Ending => "done",
            References => "stopped",
            Citation | Manuscript => "interrupted",
        };
        assert_eq!(turn["state"], expected_state, "{text}");
        counts.interruptions += usize::from(turn["state"] == "interrupted");
        if turn["state"] == "done" {
            completed += 1;
            let evidence = match topic {
                Notes => Some(("notes.md", NOTES_TEXT)),
                Ending => Some(("ending.md", ENDING_TEXT)),
                _ => None,
            };
            if !evidence.is_some_and(|(file, answer)| {
                turn["answer"] == answer && std::fs::read_to_string(folder.join(file)).as_deref().ok() == Some(answer)
            }) {
                counts.unverified += 1;
            }
        }
    }
    assert_eq!(completed, 2);
    counts
}
