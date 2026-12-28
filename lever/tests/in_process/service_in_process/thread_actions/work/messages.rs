use super::asking::{asks, assign, fleet, receipt, request};
use super::groups::open_on;
use super::*;

const FULL: &str = "full-access";
const READS: &str = "read-only+never";
const INDEPENDENT: &str = "works independently";
const UNAVAILABLE: &str = "discussion is unavailable";
const GUIDE: &str = "Use task_messages to read what this group wrote";
const MESSAGES: [&str; 2] = ["task_message", "task_messages"];

struct Group {
    working: Working,
    id: String,
    members: Vec<String>,
}

fn give_all(pair: &mut Pair, key: &str, assignments: &[Value], messages: bool) -> Value {
    let mut arguments = request(key, assignments);
    arguments["messages"] = json!(messages);
    let call = tool(pair, "main", "delegate", arguments);
    receipt(&pair.response(&call))
}

fn open_member(working: &mut Working, thread: &str, assignment: &Value, messages: bool) {
    let limited = assignment.get("access").is_some();
    let mode = match assignment["instance"].as_str().unwrap() {
        _ if limited => READS,
        "codex" => "unrestricted",
        _ => FULL,
    };
    let model = assignment["model"].as_str().unwrap();
    open_on(working, thread, thread, mode, model);
    let brief = working.prompt_in(thread, 1).unwrap();
    assert_eq!(brief.contains(GUIDE), messages, "{assignment}: {brief}");
}

fn group(assignments: &[Value], messages: bool) -> Group {
    let mut pair = fleet(HarnessKind::OpenCode, FULL);
    let receipt = give_all(&mut pair, "group", assignments, messages);
    let members: Vec<String> = receipt["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["child"].as_str().unwrap_or_else(|| panic!("{task}")).to_owned())
        .collect();
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: members[0].clone(),
    };
    for (thread, assignment) in members.iter().zip(assignments) {
        open_member(&mut working, thread, assignment, messages);
    }
    Group {
        working,
        id: receipt["group"].as_str().unwrap().to_owned(),
        members,
    }
}

impl Working {
    pub(super) fn turn_to(&mut self, thread: &str) -> String {
        thread.clone_into(&mut self.child);
        self.act_as_child();
        if thread == self.parent {
            "main".into()
        } else {
            thread.into()
        }
    }

    pub(super) fn calls_tool(&mut self, thread: &str, name: &str, arguments: Value) -> Value {
        let session = self.turn_to(thread);
        let call = tool(&self.pair, &session, name, arguments);
        self.pair.response(&call)
    }

    fn told(&mut self, thread: &str, name: &str, arguments: Value) -> Value {
        let reply = self.calls_tool(thread, name, arguments);
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
    }

    fn message_tools(&mut self, thread: &str) -> usize {
        self.turn_to(thread);
        let pair = &mut self.pair;
        let list = json!({"op":"mcp-list-tools","auth":pair.auth});
        let listed = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &list, &mut pair.log)
            .reply
            .unwrap();
        let tools = listed["tools"].as_array().unwrap();
        tools
            .iter()
            .filter(|tool| MESSAGES.contains(&tool["name"].as_str().unwrap()))
            .count()
    }
}

#[test]
fn delegates_ask_the_parent_and_each_other_by_the_same_rules_whatever_their_access_and_harness() {
    let mut pairs: Vec<_> = ["claude", "codex", "opencode", "antigravity"]
        .map(|instance| [assign(instance), assign("fake")])
        .into();
    pairs.push([assign("fake"), asks("codex", "commands")]);
    pairs.push([asks("codex", "commands"), assign("claude")]);
    pairs.push([asks("codex", "commands"), asks("codex", "commands")]);
    for pair in pairs {
        let case = format!("{} {} and {}", pair[0], pair[1]["instance"], pair[1]["access"]);
        let Group {
            mut working,
            id,
            members,
        } = group(&pair, true);
        let parent = working.parent.clone();
        let [one, two] = [&members[0], &members[1]];
        for member in &members {
            assert_eq!(working.message_tools(member), 2, "{case}");
        }
        let question = working.told(
            one,
            "task_message",
            json!({"key":"ask","to":"parent","kind":"question","text":"Which chapter?"}),
        );
        assert_eq!(question["sender"], json!({"thread":one,"turn":1}), "{case}");
        let decisions = person(&mut working.pair, &json!({"op":"decisions","version":1}));
        assert_eq!(decisions["decisions"], json!([]), "{case}");
        let page = working.told(&parent, "task_messages", json!({"group":id}));
        assert_eq!(page["messages"], json!([question]), "{case}");
        assert_eq!(page["members"].as_array().unwrap().len(), 2, "{case}");
        let answer = working.told(
            &parent,
            "task_message",
            json!({"group":id,"key":"answer","to":one,"kind":"answer","reply_to":question["id"],"text":"The second."}),
        );
        let direct = working.told(
            one,
            "task_message",
            json!({"group":id,"key":"tell","to":two,"reply_to":answer["id"],"text":"The second chapter."}),
        );
        let heard = working.told(two, "task_messages", json!({}));
        assert_eq!(heard["messages"], json!([direct]), "{case}");
        let shared = working.told(
            two,
            "task_message",
            json!({"key":"share","to":"group","reply_to":direct["id"],"text":"Checked."}),
        );
        let seen = working.told(one, "task_messages", json!({"after":direct["id"]}));
        assert_eq!(seen["messages"], json!([shared]), "{case}");
        for (to, kind) in [(two, "question"), (&parent, "answer")] {
            let refused = working.calls_tool(
                one,
                "task_message",
                json!({"key":"other","to":to,"kind":kind,"text":"Which?"}),
            );
            assert_eq!(refused["ok"], false, "{case}: {refused}");
        }
    }
}

fn shown(working: &mut Working, thread: &str) -> usize {
    let guidance = person(&mut working.pair, &json!({"op":"guidance","thread":thread}));
    let tools = guidance["capabilities"]["tools"].as_array().unwrap();
    MESSAGES.iter().filter(|name| tools.contains(&json!(name))).count()
}

#[test]
fn a_delegate_outside_a_discussion_is_told_so_and_reaches_no_other_group() {
    let Group {
        mut working,
        id,
        members,
    } = group(&[assign("fake"), assign("claude")], false);
    let parent = working.parent.clone();
    let child = members[0].clone();
    let talking = give_all(
        {
            working.turn_to(&parent);
            &mut working.pair
        },
        "talking",
        &[assign("codex")],
        true,
    );
    let post = |group: Option<&Value>| {
        let mut post = json!({"key":"note","to":"group","text":"Twelve pages."});
        if let Some(group) = group {
            post["group"] = group.clone();
        }
        post
    };
    assert_eq!(working.message_tools(&child), 2);
    for (name, own, other) in [
        ("task_message", post(None), post(Some(&talking["group"]))),
        ("task_messages", json!({}), json!({"group":talking["group"]})),
    ] {
        refused(&working.calls_tool(&child, name, own), INDEPENDENT);
        refused(&working.calls_tool(&child, name, other), UNAVAILABLE);
    }
    refused(
        &working.calls_tool(&child, "task_message", post(Some(&json!(id)))),
        INDEPENDENT,
    );
    assert_eq!(shown(&mut working, &child), 2);
    let helper = tool(&working.pair, "helper", "task_messages", json!({}));
    assert_eq!(working.pair.response(&helper)["ok"], false);

    working.end(&child, 1);
    let sent = json!({"op":"send","thread":child,"text":"What else?"});
    assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
    assert!(working.prompt_in(&child, 2).is_some());
    refused(
        &working.calls_tool(&child, "task_messages", json!({})),
        "Give the group ID from the assignment receipt.",
    );
    working.end(&child, 2);
    assert_eq!(working.promote()["reply"], "ok");
    let sent = json!({"op":"send","thread":child,"text":"And now?"});
    assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
    assert!(working.prompt_in(&child, 3).is_some());
    assert_eq!((working.message_tools(&child), shown(&mut working, &child)), (2, 2));
    refused(
        &working.calls_tool(&child, "task_messages", json!({})),
        "Give the group ID from the assignment receipt.",
    );
    let count = "SELECT CAST(count(*) AS TEXT) FROM task_messages WHERE ?1<>''";
    assert_eq!(working.text(count, &child), "0");
}

#[test]
fn a_continued_delegate_exchanges_messages_only_for_an_assignment_that_asks_for_them() {
    let Group {
        mut working, members, ..
    } = group(&[assign("fake")], false);
    let parent = working.parent.clone();
    let child = members[0].clone();
    working.end(&child, 1);
    let mut group = String::new();
    for (turn, messages) in [(2, true), (3, false), (4, true)] {
        let mut again = assign("fake");
        again["continue_child"] = json!(child);
        working.turn_to(&parent);
        let receipt = give_all(&mut working.pair, &turn.to_string(), &[again], messages);
        assert_eq!(receipt["tasks"][0]["child"], json!(child), "{receipt}");
        let brief = working.prompt_in(&child, turn).unwrap();
        assert_eq!(brief.contains(GUIDE), messages, "{brief}");
        let read = working.calls_tool(&child, "task_messages", json!({}));
        if messages {
            assert_eq!(read["ok"], true, "{read}");
            if !group.is_empty() {
                let earlier = working.calls_tool(&child, "task_messages", json!({"group":group}));
                refused(&earlier, UNAVAILABLE);
            }
            receipt["group"].as_str().unwrap().clone_into(&mut group);
        } else {
            refused(&read, INDEPENDENT);
        }
        working.end(&child, turn);
    }
}

#[test]
fn a_delegate_whose_mode_is_lowered_as_it_works_stays_in_the_discussion() {
    let Group {
        mut working,
        id,
        members,
    } = group(&[assign("fake"), assign("claude")], true);
    let parent = working.parent.clone();
    let child = members[0].clone();
    working.reports(&child, &child, "ask-first");
    assert_eq!(
        working.text("SELECT mode FROM threads WHERE id=?1", &child),
        "ask-first"
    );
    let note = working.told(
        &child,
        "task_message",
        json!({"key":"note","to":"group","text":"Twelve pages."}),
    );
    let page = working.told(&parent, "task_messages", json!({"group":id}));
    assert_eq!(page["messages"], json!([note]));
    assert_eq!(page["members"].as_array().unwrap().len(), 2);
}

#[test]
fn a_message_is_checked_against_the_parent_and_the_folder_as_they_are_now() {
    for (change, writer_talks, reader_talks) in [
        ("mode=mode", true, true),
        ("mode='ask-first'", false, true),
        ("mode='configured'", false, false),
        ("cwd='/var'", false, false),
    ] {
        let Group {
            mut working, members, ..
        } = group(&[assign("fake"), asks("codex", "commands")], true);
        if change == "mode='ask-first'" {
            working.pair.harness.set_session_mode("main", "ask-first");
        }
        let update = format!("UPDATE threads SET {change} WHERE id=?1");
        working.pair.db.execute(&update, [&working.parent]).unwrap();
        for (member, talks) in members.iter().zip([writer_talks, reader_talks]) {
            let read = working.calls_tool(member, "task_messages", json!({}));
            assert_eq!(read["ok"], talks, "{change} {member}: {read}");
        }
    }
}
