use super::{TOOL_DELEGATE, TOOL_PROJECT_GOAL};
use crowbar_protocol::lever::{ChangeGoal, GOAL_VERSION, GoalChange, MAX_GOAL_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Request {
    List {
        after: Option<u64>,
    },
    Add {
        key: String,
        text: String,
        done_when: Option<String>,
        stop_when: Option<String>,
    },
    Correct {
        key: String,
        goal: String,
        expected_revision: u64,
        text: String,
        done_when: Option<String>,
        stop_when: Option<String>,
    },
}

impl Request {
    pub(crate) fn parse(args: &Value) -> Option<Self> {
        let request = Self::deserialize(args).ok()?;
        let valid = crate::project::copies::valid_id;
        let positive = |n: u64| (1..=i64::MAX as u64).contains(&n);
        match &request {
            Self::List { after } if after.is_none_or(positive) => Some(request),
            Self::Add { key, .. } if valid(key) => Some(request),
            Self::Correct {
                key,
                goal,
                expected_revision,
                ..
            } if valid(key) && valid(goal) && positive(*expected_revision) => Some(request),
            _ => None,
        }
    }

    pub(crate) fn change(self, project: String, thread: &str, turn: u64) -> Option<ChangeGoal> {
        let (key, change) = match self {
            Self::List { .. } => return None,
            Self::Add {
                key,
                text,
                done_when,
                stop_when,
            } => (
                key,
                GoalChange::Add {
                    turn,
                    text,
                    done_when,
                    stop_when,
                },
            ),
            Self::Correct {
                key,
                goal,
                expected_revision,
                text,
                done_when,
                stop_when,
            } => (
                key,
                GoalChange::Correct {
                    goal,
                    expected_revision,
                    text,
                    done_when,
                    stop_when,
                },
            ),
        };
        Some(ChangeGoal {
            version: GOAL_VERSION,
            project,
            thread: thread.into(),
            key,
            change,
        })
    }
}

pub(crate) fn offer(tools: &mut Vec<Value>) {
    if let Some(delegate) = tools.iter_mut().find(|tool| tool["name"] == TOOL_DELEGATE) {
        delegate["inputSchema"]["properties"]["goal"] = json!({
            "type":"object","required":["goal","expected_revision"],"additionalProperties":false,
            "description":"For a project goal, use its current ID and revision from project_goal. One goal per group. Keep an explicit target. Only the main session replying to the person can choose a goal.",
            "properties":{
                "goal":{"type":"string","minLength":1,"maxLength":128},
                "expected_revision":{"type":"integer","minimum":1}
            }
        });
    }
    tools.push(json!({
        "name":TOOL_PROJECT_GOAL,
        "description":"Route the person’s request in this project conversation. Answer quick questions here. Respect a request to plan first. List goals for current instructions, work, waits, decisions and evidence links. Recheck stale or unavailable sources. Keep a chosen target. Add each independent outcome separately. Correct only a goal the person revises. If the choice changes the work or access and is unclear, ask one focused question before acting. A correction stops earlier work for that goal and starts nothing. Check sent work before proceeding and never repeat an uncertain effect. Give independent work with delegate and its goal field, using a fresh brief for an eligible child. A native helper stays in this thread. Keep explicit harness, copy and access choices. If capacity runs out or a harness refuses, leave the goal open and report what did not start. Never switch harnesses automatically. Use the returned goal and destination links to show where each request went. Only the live main session replying to the person can use this tool. A goal grants no access or approval.",
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":true,"openWorldHint":false},
        "inputSchema":{
            "type":"object","required":["action"],"additionalProperties":false,
            "properties":{
                "action":{"type":"string","enum":["list","add","correct"]},
                "after":{"type":"integer","minimum":1,"description":"List only. Continue at next from the previous page."},
                "key":{"type":"string","minLength":1,"maxLength":128,"description":"Required for add or correct. Choose a new key for each change. Reuse it only to retry the same change."},
                "goal":{"type":"string","minLength":1,"maxLength":128,"description":"Correct only. The open goal’s ID."},
                "expected_revision":{"type":"integer","minimum":1,"description":"Correct only. The current revision."},
                "text":{"type":"string","minLength":1,"maxLength":MAX_GOAL_BYTES,"description":"Required for add or correct. The whole outcome, up to 4096 UTF-8 bytes. Leave private input and shares out."},
                "done_when":{"type":"string","maxLength":MAX_GOAL_BYTES,"description":"Completion condition. Omit to keep it, or clear with an empty string."},
                "stop_when":{"type":"string","maxLength":MAX_GOAL_BYTES,"description":"Stopping condition. Omit to keep it, or clear with an empty string."}
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_project_offer_allows_a_goal_and_preserves_the_delegation_contract() {
        let mut tools = super::super::task_tool_definitions();
        let ordinary = tools.clone();
        assert!(!ordinary.iter().any(|t| t["name"] == TOOL_PROJECT_GOAL));
        offer(&mut tools);
        let goal = tools.pop().unwrap();
        assert_eq!(goal["name"], TOOL_PROJECT_GOAL);
        assert_eq!(
            goal["inputSchema"]["properties"]["action"]["enum"],
            json!(["list", "add", "correct"])
        );
        assert_eq!(goal["inputSchema"]["additionalProperties"], false);
        let description = goal["description"].as_str().unwrap();
        for direction in [
            "quick questions",
            "plan first",
            "one focused question",
            "access choices",
            "starts nothing",
            "never repeat",
            "fresh brief",
            "Never switch harnesses",
            "no access or approval",
        ] {
            assert!(description.contains(direction), "{direction}");
        }
        let delegate = tools.iter_mut().find(|tool| tool["name"] == TOOL_DELEGATE).unwrap();
        let target = delegate["inputSchema"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("goal")
            .unwrap();
        assert_eq!(target["required"], json!(["goal", "expected_revision"]));
        assert_eq!(target["additionalProperties"], false);
        assert_eq!(tools, ordinary);
        let mut without_delegation = Vec::new();
        offer(&mut without_delegation);
        assert_eq!(without_delegation, [goal]);
        assert!(super::super::private_tool_detail("other", "mcp__crowbar__project_goal"));
        assert!(super::super::needs_no_second_ask(TOOL_PROJECT_GOAL, &[]));
    }

    #[test]
    fn the_call_supplies_neither_the_source_of_authority_nor_a_lifecycle_transition() {
        let add = json!({"action":"add","key":"proof","text":"Review the proof"});
        let correct =
            json!({"action":"correct","key":"change","goal":"g-one","expected_revision":4,"text":"Check the map"});
        let list = json!({"action":"list"});
        for valid in [&add, &correct, &list] {
            assert!(Request::parse(valid).is_some());
            for field in [
                "project",
                "thread",
                "turn",
                "actor",
                "assignment",
                "approval",
                "access",
                "from_person",
            ] {
                let mut forged = valid.clone();
                forged[field] = json!("1");
                assert!(Request::parse(&forged).is_none(), "{forged}");
            }
        }
        for action in ["finish", "stop", "resume", "reopen", "edit", "delegate", "approve"] {
            let mut forbidden = correct.clone();
            forbidden["action"] = json!(action);
            assert!(Request::parse(&forbidden).is_none());
        }
        let saved = Request::parse(&add)
            .unwrap()
            .change("p-one".into(), "t-first", 5)
            .unwrap();
        assert_eq!(saved.project, "p-one");
        assert_eq!(saved.thread, "t-first");
        assert!(matches!(saved.change, GoalChange::Add { turn: 5, .. }));
        for field in ["key", "goal"] {
            for id in ["", "  ", "line\nbreak", &"界".repeat(43)] {
                let mut bad = correct.clone();
                bad[field] = json!(id);
                assert!(Request::parse(&bad).is_none());
            }
        }
        for n in [0, 1, i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX] {
            let mut bad = correct.clone();
            bad["expected_revision"] = json!(n);
            let allowed = n > 0 && i64::try_from(n).is_ok();
            assert_eq!(Request::parse(&bad).is_some(), allowed);
            assert_eq!(Request::parse(&json!({"action":"list","after":n})).is_some(), allowed);
        }
    }
}
