// SPDX-License-Identifier: MIT
//! The person's threads a `request_thread` request can be answered with. The
//! list never travels with the request: each client makes it from the threads
//! the person already sees.

use super::{RequestState, RequestWire, ThreadChoice, ThreadRequest, ThreadSummary};

impl ThreadChoice {
    /// Names `thread` as the person sees it, with or without a title.
    pub fn new(thread: String, title: &str, project: Option<String>) -> Self {
        let title = match title.trim() {
            "" => "Untitled thread",
            title => title,
        };
        Self {
            thread,
            title: title.to_owned(),
            project,
        }
    }
}

/// A thread the person can choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadOffer {
    pub choice: ThreadChoice,
    pub updated: i64,
    /// Its text would go to a harness or Model other than its own.
    pub new_recipient: bool,
}

impl ThreadOffer {
    /// Whether the title or the project has every one of `words`.
    pub fn matches(&self, words: &str) -> bool {
        let project = self.choice.project.as_deref().unwrap_or_default();
        let text = format!("{}\n{project}", self.choice.title).to_lowercase();
        words.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

/// The threads the person can let `asking` read, the most recent first. Side
/// threads, assigned tasks and archived threads are not among them.
pub fn thread_offers(
    threads: &[ThreadSummary],
    asking: &str,
    project_name: impl Fn(&str) -> Option<String>,
) -> Vec<ThreadOffer> {
    let reader = threads.iter().find(|thread| thread.thread == asking);
    let mut offers: Vec<_> = threads
        .iter()
        .filter(|thread| {
            thread.thread != asking
                && !thread.archived
                && thread.parent.is_none()
                && thread.side.as_ref().is_none_or(|side| side.independent)
        })
        .map(|thread| ThreadOffer {
            choice: ThreadChoice::new(
                thread.thread.clone(),
                &thread.title,
                thread.project.as_deref().and_then(&project_name),
            ),
            updated: thread.updated,
            new_recipient: reader
                .is_none_or(|reader| (&reader.instance, &reader.model) != (&thread.instance, &thread.model)),
        })
        .collect();
    offers.sort_by_key(|offer| std::cmp::Reverse(offer.updated));
    offers
}

impl ThreadRequest {
    /// The words a list of `offers` starts with: the Agent's when they match
    /// one of them.
    pub fn first_search(&self, offers: &[ThreadOffer]) -> &str {
        self.search
            .as_deref()
            .filter(|words| offers.iter().any(|offer| offer.matches(words)))
            .unwrap_or_default()
    }
}

impl RequestWire {
    /// How a `request_thread` request ended, or what it still allows.
    /// `working` says whether the turn that asked still works.
    pub fn thread_receipt(&self, working: bool) -> &'static str {
        thread_receipt(&self.state, self.answer.as_deref(), self.choice.as_deref(), working)
    }
}

/// See [`RequestWire::thread_receipt`].
pub fn thread_receipt(
    state: &RequestState,
    answer: Option<&str>,
    request: Option<&ThreadRequest>,
    working: bool,
) -> &'static str {
    match (state, request.filter(|request| request.chosen.is_some())) {
        (RequestState::Waiting, _) => "Waiting for you",
        (_, Some(request)) if request.readable && working => "Readable this turn",
        (_, Some(_)) => "Access ended",
        (RequestState::Answered, None) => "Not allowed",
        (RequestState::Withdrawn, None) if answer == Some("timed_out") => "Timed out",
        _ => "Withdrawn",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn summary() -> impl Strategy<Value = ThreadSummary> {
        let name = "[a-zA-ZÀ-ÿ ]{0,8}";
        let one = || proptest::option::of("[ab]");
        (name, one(), one(), one(), any::<[bool; 4]>(), 0i64..4).prop_map(
            |(title, project, instance, model, [archived, task, side, independent], updated)| {
                let mut value = serde_json::json!({
                    "thread":"", "title":title, "archived":archived, "updated":updated,
                    "project":project, "instance":instance, "model":model,
                });
                if task {
                    value["parent"] =
                        serde_json::json!({"access":"parent","independent":independent,"thread":"p","turn":1,"group":"g","task":"k"});
                }
                if side {
                    value["side"] =
                        serde_json::json!({"thread":"p","turn":1,"independent":independent,"context":"native"});
                }
                serde_json::from_value(value).unwrap()
            },
        )
    }

    proptest! {
        #[test]
        fn only_ordinary_threads_are_offered_newest_first_and_the_agents_words_never_empty_the_list(
            mut threads in proptest::collection::vec(summary(), 1..8),
            search in proptest::option::of("[a-zA-Z ]{0,3}"),
        ) {
            for (index, thread) in threads.iter_mut().enumerate() {
                thread.thread = format!("t-{index}");
            }
            let name = |id: &str| (id == "a").then(|| "Book".to_owned());
            let offers = thread_offers(&threads, "t-0", name);
            prop_assert!(offers.is_sorted_by(|a, b| a.updated >= b.updated));
            for thread in &threads {
                let offer = offers.iter().find(|offer| offer.choice.thread == thread.thread);
                let attached = thread.side.as_ref().is_some_and(|side| !side.independent);
                let ordinary = !thread.archived && thread.parent.is_none() && !attached;
                prop_assert_eq!(offer.is_some(), ordinary && thread.thread != "t-0");
                if let Some(offer) = offer {
                    let same = thread.instance == threads[0].instance && thread.model == threads[0].model;
                    prop_assert_eq!(offer.new_recipient, !same);
                    let project = thread.project.as_deref().and_then(name);
                    prop_assert_eq!(&offer.choice.project, &project);
                    prop_assert!(!offer.choice.title.is_empty() && offer.matches(&offer.choice.title));
                }
            }
            let request = ThreadRequest { search, ..Default::default() };
            let shown = offers.iter().filter(|offer| offer.matches(request.first_search(&offers))).count();
            prop_assert_eq!(shown == 0, offers.is_empty());
        }
    }
}
