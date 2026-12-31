use super::{CLAUDE_REPLY, Lab, applying};
use crate::common::{live_log_entries, read_until, resume, text_of, turn_events};
use crowbar_protocol::lever::{MAX_DEFINITION_BYTES, MAX_SESSION_INSTRUCTION_BYTES};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const READ: &str = "read_personal_skill";
const ASK: &str = "Use the review tools";
const SKILL: &str = "global/skills/check/SKILL.md";
const NAME: &str = "check";
const DESCRIPTION: &str = "Review a chapter’s examples.";

fn skill(name: &str, description: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n")
}

fn check(body: &str) -> String {
    skill(NAME, DESCRIPTION, body)
}

impl Lab {
    fn skill_catalog(&self, instance: &str, thread: &str) -> String {
        match instance {
            "fixture" => self.codex_told(thread).pop().unwrap_or_default(),
            "claude" => self.claude_told().pop().unwrap().as_str().unwrap_or_default().into(),
            _ => self
                .opencode_told(instance)
                .pop()
                .unwrap()
                .as_str()
                .unwrap_or_default()
                .into(),
        }
    }

    fn read_skills(&mut self, thread: Option<&str>, cwd: &Path, requests: &[Value]) -> (String, Vec<Value>) {
        let calls: Vec<_> = requests
            .iter()
            .map(|args| json!({"name":READ,"arguments":args}))
            .collect();
        self.call_skills(thread, cwd, &calls)
    }

    fn call_skills(&mut self, thread: Option<&str>, cwd: &Path, calls: &[Value]) -> (String, Vec<Value>) {
        fs::write(self.dir.0.join("tool-calls"), json!(calls).to_string()).unwrap();
        let (id, events) = self.send(thread, "fixture", cwd, ASK);
        let answers: Value = serde_json::from_str(&text_of(&events)).unwrap();
        assert!(answers["tools"].as_array().unwrap().contains(&json!(READ)));
        let replies = answers["replies"].as_array().unwrap();
        assert_eq!(replies.len(), calls.len());
        (id, replies.clone())
    }
}

#[test]
fn one_name_can_identify_a_skill_a_role_and_a_team_without_combining_their_instructions() {
    let mut lab = Lab::new();
    lab.start();
    let (project, folder) = lab.project("book");
    let role = format!("project/{project}/roles/check.md");
    let team = "global/teams/check.json";
    let wording = "Review the citations separately.";
    let body = check("Read the chapter and compare the totals.");
    lab.save(SKILL, None, &body);
    lab.save(&role, None, wording);
    lab.save(team, None, r#"{"members":[{"role":"check"}]}"#);
    lab.ask(json!({"op":"instances"}));
    let models = lab.ask(json!({"op":"models","instance":"fixture","cwd":folder}));
    assert_eq!(models["reply"], "models", "{models}");

    let calls = [
        json!({"name":READ,"arguments":{"name":NAME}}),
        json!({"name":"delegate_targets","arguments":{"instance":"fixture"}}),
    ];
    let (thread, replies) = lab.call_skills(None, &folder, &calls);
    assert_eq!(replies[0], json!({"path":SKILL,"text":body}));
    let saved = &replies[1]["saved"];
    for (offers, path) in [(&saved["roles"]["fixture"], role.as_str()), (&saved["teams"], team)] {
        let choice = offers
            .as_array()
            .and_then(|items| items.iter().find(|item| item["name"] == NAME));
        assert_eq!(
            choice.map(|item| &item["source"]["selected"]),
            Some(&json!(path)),
            "{replies:?}"
        );
    }
    let text = lab.skill_catalog("fixture", &thread);
    assert!(text.contains(DESCRIPTION) && !text.contains(wording));
    assert!(!saved.to_string().contains(wording) && !saved.to_string().contains(DESCRIPTION));
    assert_eq!(applying(&lab.of(&thread)["started"]), [(SKILL, "applies")]);
}

#[test]
fn machine_activity_keeps_personal_skill_text_out_of_limits_and_the_project_report() {
    let mut lab = Lab::new();
    lab.start();
    let (project, folder) = lab.project("book");
    let passage = "Check all the chapter headings.";
    lab.save(SKILL, None, &check(passage));
    let calls = [
        json!({"name":READ,"arguments":{"name":NAME}}),
        json!({"name":"work_limits","arguments":{}}),
    ];
    let (thread, replies) = lab.call_skills(None, &folder, &calls);
    assert_eq!(replies[0], json!({"path":SKILL,"text":check(passage)}));
    let limits = &replies[1];
    assert_eq!(limits["turn"], 1, "{limits}");
    assert!(limits["elapsed_seconds"].is_u64());
    assert_eq!(limits["ended"], false);
    assert!(limits.get("deadline").is_none());
    assert!(limits["shared_project"].is_object());
    let report = lab.ask(json!({"op":"inspect-activity","request":1,"query":{"action":"read"}}));
    let row = &report["report"]["threads"][0];
    assert_eq!(row["thread"], thread, "{report}");
    assert_eq!(row["project"], project);
    for response in [limits, &report] {
        let text = response.to_string();
        assert!(!text.contains(passage) && !text.contains(SKILL));
    }
}

#[test]
fn each_harness_gets_only_the_personal_skills_for_its_scope_and_project() {
    let mut lab = Lab::new();
    lab.start();
    let (book, folder) = lab.project("book");
    let (_, other) = lab.project("other");
    let project = format!("project/{book}/skills/check/SKILL.md");
    let claude = "harness/claude/skills/check/SKILL.md";
    let machine = "machine/desk/skills/check/SKILL.md";
    for (path, description) in [
        (SKILL, "Global only"),
        (machine, "Machine only"),
        (claude, "Claude only"),
        (&project, "Book only"),
        ("machine/other/skills/check/SKILL.md", "Wrong machine"),
        ("harness/other/skills/check/SKILL.md", "Wrong harness"),
    ] {
        lab.save(path, None, &skill(NAME, description, "Load details on demand."));
    }
    lab.save(
        "global/skills/index/SKILL.md",
        None,
        &skill("index", "Index entries.", "Read later."),
    );
    lab.save("global/instructions/check.md", None, "Keep the instruction too.");
    for instance in ["fixture", "claude", "opencode"] {
        for (cwd, winner, expected) in [
            (&folder, project.as_str(), "Book only"),
            (
                &other,
                if instance == "claude" { claude } else { machine },
                if instance == "claude" {
                    "Claude only"
                } else {
                    "Machine only"
                },
            ),
        ] {
            let thread = lab.turn(None, instance, cwd);
            let text = lab.skill_catalog(instance, &thread);
            assert!(
                text.contains(READ) && text.contains(expected) && text.contains("Index entries."),
                "{instance}: {text}"
            );
            assert!(text.contains("Keep the instruction too."));
            let checks: Vec<_> = text
                .lines()
                .filter_map(|line| line.strip_prefix("- check — "))
                .collect();
            assert_eq!(checks, [expected]);
            assert!(!text.contains("Wrong") && !text.contains("on demand.") && !text.contains("Read later."));
            let seen = lab.of(&thread);
            assert!(seen["capabilities"]["tools"].as_array().unwrap().contains(&json!(READ)));
            let offered = applying(&seen["started"]);
            assert!(offered.contains(&(winner, "applies")), "{seen}");
            assert!(offered.contains(&(SKILL, "replaced")), "{seen}");
            assert_eq!(offered, applying(&seen["harnesses"][0]["instructions"]));
            assert!(!seen.to_string().contains("Load details"));
            assert_eq!(seen["started"]["changed"], false);
        }
    }
    let project = lab.guidance(json!({"project":book}));
    for harness in project["harnesses"].as_array().unwrap() {
        assert!(applying(&harness["instructions"]).contains(&(SKILL, "replaced")));
        if harness["instance"] == "plain" {
            assert!(harness["instructions"]["withheld"].as_str().unwrap().contains("skills"));
        }
    }
}

#[test]
fn idle_threads_show_the_skill_reader_only_when_the_harness_supports_it() {
    let mut lab = Lab::new();
    lab.start();
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Check the opening."));
    let threads =
        ["fixture", "claude", "opencode", "plain"].map(|instance| (instance, lab.turn(None, instance, &folder)));
    lab.restart();
    for (instance, thread) in threads {
        let seen = lab.of(&thread);
        let available = seen["capabilities"]["tools"].as_array().unwrap().contains(&json!(READ));
        assert_eq!(available, instance != "plain", "{instance}");
    }
}

#[test]
fn personal_skills_load_on_demand_without_changing_same_named_repository_or_harness_skills() {
    let mut lab = Lab::new();
    let arguments = json!({"name":NAME});
    let claude = json!({"version":"2.1.345","rules":[{"contains":ASK,"steps":[
        {"step":"call_mcp","id":"read","server":"crowbar","tool":READ,"arguments":arguments},
        {"step":"text","text":"Reviewed"}
    ]}]});
    let opencode = json!({"match":ASK,"steps":[{"kind":"mcp_call","id":"read","tool":READ,"arguments":arguments,
        "send_meta_session":true,"reply":"{mcp_result}"}]});
    lab.start_with(claude, vec![opencode]);
    let (_, folder) = lab.project("book");
    let own = check("Read the saved wording.\r\n  Leave the quotes intact.");
    lab.save(SKILL, None, &own);
    let paths = [
        folder.join(".agents/skills"),
        folder.join(".claude/skills"),
        folder.join(".opencode/skills"),
        lab.dir.0.join("skills"),
        lab.dir.0.join("claude/skills"),
        lab.dir.0.join("opencode/skills"),
        lab.dir.0.join("lever-home/.agents/skills"),
    ];
    let native = check("Keep the native version.");
    for dir in &paths {
        fs::create_dir_all(dir.join(NAME)).unwrap();
        fs::write(dir.join("check/SKILL.md"), &native).unwrap();
    }
    fs::write(
        lab.dir.0.join("lever-home/.crowbar-agent").join(SKILL),
        check("Unsaved."),
    )
    .unwrap();
    let (codex, results) = lab.read_skills(None, &folder, std::slice::from_ref(&arguments));
    assert_eq!(results, [json!({"path":SKILL,"text":own})]);
    let (opencode, events) = lab.send(None, "opencode", &folder, ASK);
    assert_eq!(serde_json::from_str::<Value>(&text_of(&events)).unwrap(), results[0]);
    let (claude, _) = lab.send(None, "claude", &folder, ASK);
    let log = live_log_entries(&lab.dir.0.join("claude.log"));
    assert!(
        log.iter()
            .any(|event| event["event"] == "mcp" && event["id"] == "read" && event["ok"] == true),
        "{log:?}"
    );
    let record = resume(lab.peer.as_mut().unwrap(), &claude);
    assert!(!record.to_string().contains("Read the saved wording."));
    for (thread, instance) in [(codex, "fixture"), (claude, "claude"), (opencode, "opencode")] {
        let text = lab.skill_catalog(instance, &thread);
        if instance == "claude" {
            assert!(text.starts_with(&format!("{CLAUDE_REPLY}\n\n## Personal skills\n")));
        }
        assert!(text.contains(DESCRIPTION) && text.contains(READ), "{text}");
        assert!(!text.contains("Unsaved.") && !text.contains("native version") && !text.contains("Read the saved"));
    }
    for dir in paths {
        assert_eq!(fs::read_to_string(dir.join("check/SKILL.md")).unwrap(), native);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }
}

#[test]
fn claude_combines_the_instances_prompt_file_and_text_with_personal_guidance_on_each_start() {
    let mut lab = Lab::new();
    lab.claude_args = vec![
        json!("--append-system-prompt-file=unused.txt"),
        json!("--append-system-prompt=Unused."),
        json!("--append-system-prompt-file"),
        json!("extra notes.txt"),
        json!("--append-system-prompt=Use plain language."),
    ];
    lab.start();
    let (_, folder) = lab.project("book");
    let file = folder.join("extra notes.txt");
    fs::write(&file, "Check dates.").unwrap();
    let revision = lab.save(SKILL, None, &check("Only on request."));
    let thread = lab.turn(None, "claude", &folder);
    let prompt = lab.skill_catalog("claude", &thread);
    assert!(prompt.starts_with(&format!(
        "{CLAUDE_REPLY}\n\nCheck dates.\n\nUse plain language.\n\n## Personal skills"
    )));
    assert!(prompt.contains(DESCRIPTION) && !prompt.contains("Only on request."));
    assert_eq!(lab.of(&thread)["started"]["changed"], false);

    let path = "global/instructions/format.md";
    let edits = lab.save(path, None, "Use Markdown.");
    fs::write(&file, "Check amounts.").unwrap();
    lab.restart();
    lab.turn(Some(&thread), "claude", &folder);
    let prompt = lab.skill_catalog("claude", &thread);
    let instructions = super::told(&[(path, "Use Markdown.")]);
    let prefix =
        format!("{CLAUDE_REPLY}\n\nCheck amounts.\n\nUse plain language.\n\n{instructions}\n\n## Personal skills");
    assert!(prompt.starts_with(&prefix), "{prompt}");
    assert!(prompt.contains(DESCRIPTION) && !prompt.contains("Check dates."));
    assert_eq!(lab.of(&thread)["started"]["changed"], false);
    lab.remove(SKILL, &revision);
    lab.remove(path, &edits);
    lab.restart();
    lab.turn(Some(&thread), "claude", &folder);
    let prompt = lab.skill_catalog("claude", &thread);
    assert_eq!(
        prompt,
        format!("Check amounts.\n\n{CLAUDE_REPLY}\n\nUse plain language.")
    );
}

#[test]
fn claude_keeps_its_own_prompt_when_its_file_is_too_large_to_combine_with_a_skill_list() {
    let mut lab = Lab::new();
    lab.claude_args = vec![json!("--append-system-prompt-file=extra.txt")];
    let claude = json!({"version":"2.1.345","rules":[{"contains":ASK,"steps":[
        {"step":"call_mcp","id":"read","server":"crowbar","tool":READ,"arguments":{"name":NAME}},
        {"step":"text","text":"Reviewed"}
    ]}]});
    lab.start_with(claude, vec![]);
    let (_, folder) = lab.project("book");
    let text = "x".repeat(MAX_SESSION_INSTRUCTION_BYTES + 1);
    fs::write(folder.join("extra.txt"), &text).unwrap();
    lab.save("machine/other/skills/check/SKILL.md", None, &check("Elsewhere."));
    let empty = lab.turn(None, "claude", &folder);
    assert!(lab.of(&empty)["started"]["withheld"].is_null());
    lab.save(SKILL, None, &check("Read only if listed."));
    let (thread, _) = lab.send(None, "claude", &folder, ASK);
    let prompt = lab.skill_catalog("claude", &thread);
    assert!(prompt.starts_with(&text) && prompt.ends_with(CLAUDE_REPLY));
    assert!(!prompt.contains(DESCRIPTION));
    let started = &lab.of(&thread)["started"];
    assert!(
        started["withheld"]
            .as_str()
            .unwrap()
            .contains("--append-system-prompt-file")
    );
    assert!(applying(started).is_empty());
    let log = live_log_entries(&lab.dir.0.join("claude.log"));
    assert!(
        log.iter()
            .any(|event| event["event"] == "mcp" && event["id"] == "read" && event["ok"] == false)
    );
}

#[test]
fn personal_skills_follow_the_saved_session_even_across_a_body_only_edit_then_removal() {
    let mut lab = Lab::new();
    lab.start();
    let (book, folder) = lab.project("book");
    let (_, other) = lab.project("other");
    let path = format!("project/{book}/skills/check/SKILL.md");
    lab.save("global/instructions/near.md", None, "An instruction is not a skill.");
    let first = lab.save(&path, None, &check("First."));
    let ask = json!({"name":NAME});
    let (thread, read) = lab.read_skills(None, &folder, std::slice::from_ref(&ask));
    assert_eq!(read, [json!({"path":path,"text":check("First.")})]);
    let claude = lab.turn(None, "claude", &folder);
    let opencode = lab.turn(None, "opencode", &folder);
    let (second_thread, elsewhere) = lab.read_skills(None, &other, std::slice::from_ref(&ask));
    assert!(elsewhere[0]["error"].is_string(), "{elsewhere:?}");
    let (_, unverified) = lab.call_skills(
        Some(&thread),
        &folder,
        &[
            json!({"name":READ,"arguments":ask,"caller":"absent"}),
            json!({"name":READ,"arguments":ask,"caller":format!("native-{second_thread}")}),
        ],
    );
    assert!(
        unverified.iter().all(|answer| answer["error"].is_string()),
        "{unverified:?}"
    );
    let (_, refused) = lab.read_skills(
        Some(&thread),
        &folder,
        &[
            json!({"name":"near"}),
            json!({"name":path}),
            json!({"name":NAME,"path":path}),
            json!({"name":NAME,"revision":first}),
        ],
    );
    assert!(refused.iter().all(|answer| answer["error"].is_string()), "{refused:?}");
    let second = lab.save(&path, Some(&first), &check("Second."));
    let (_, again) = lab.read_skills(Some(&thread), &folder, std::slice::from_ref(&ask));
    assert_eq!(again, read);
    for id in [&thread, &opencode, &claude] {
        assert_eq!(lab.of(id)["started"]["changed"], true);
    }
    lab.restart();
    let (_, changed) = lab.read_skills(Some(&thread), &folder, std::slice::from_ref(&ask));
    assert_eq!(changed, [json!({"path":path,"text":check("Second.")})]);
    lab.remove(&path, &second);
    lab.restart();
    let (_, gone) = lab.read_skills(Some(&thread), &folder, &[ask]);
    assert!(gone[0]["error"].is_string(), "{gone:?}");
    for (id, instance) in [(&thread, "fixture"), (&opencode, "opencode"), (&claude, "claude")] {
        if instance != "fixture" {
            lab.turn(Some(id), instance, &folder);
        }
        assert!(!lab.skill_catalog(instance, id).contains(DESCRIPTION));
        assert_eq!(lab.of(id)["started"]["changed"], false);
    }
}

#[test]
fn a_working_native_helper_has_no_skill_list_of_its_own() {
    let mut lab = Lab::new();
    lab.start();
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Check the opening."));
    let gate = lab.dir.0.join("hold-child");
    fs::write(&gate, "").unwrap();
    let sent = lab.ask(json!({"op":"send","instance":"fixture","cwd":folder,"text":"child skill"}));
    let thread = sent["thread"].as_str().unwrap();
    let peer = lab.peer.as_mut().unwrap();
    let child = read_until(peer, |event| {
        matches!(event["event"].as_str(), Some("subagent" | "failed" | "done"))
    });
    assert_eq!(child["state"], "working", "{child}");
    fs::remove_file(gate).unwrap();
    let events = turn_events(peer, thread, 1);
    let reply: Value = serde_json::from_str(&text_of(&events)).unwrap();
    assert_eq!(reply["isError"], true, "{reply}");
    assert!(!reply.to_string().contains("Check the opening."));
    let (_, read) = lab.read_skills(Some(thread), &folder, &[json!({"name":NAME})]);
    assert_eq!(read, [json!({"path":SKILL,"text":check("Check the opening.")})]);
}

#[test]
fn a_claude_helper_cannot_read_the_parents_personal_skill_through_the_shared_bridge() {
    let mut lab = Lab::new();
    let read = |id| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":READ,"arguments":{"name":NAME}});
    let claude = json!({"version":"2.1.345","rules":[{"contains":ASK,"steps":[
        {"step":"subagent","task_id":"helper","tool_use_id":"helper-step","description":"Check","prompt":"Help",
            "steps":[read("helper-call"),{"step":"text","text":"Finished"}]},
        read("parent-call"),{"step":"text","text":"Reviewed"}
    ]}]});
    lab.start_with(claude, vec![]);
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Check the opening."));
    let (thread, _) = lab.send(None, "claude", &folder, ASK);
    let calls = live_log_entries(&lab.dir.0.join("claude.log"))
        .into_iter()
        .filter(|event| event["event"] == "mcp")
        .map(|event| json!([event["id"], event["ok"]]))
        .collect::<Vec<_>>();
    assert_eq!(calls, [json!(["helper-call", false]), json!(["parent-call", true])]);
    let record = resume(lab.peer.as_mut().unwrap(), &thread);
    assert!(!record.to_string().contains("Check the opening."));
}

#[test]
fn an_opencode_skill_call_needs_the_callers_session_even_with_a_valid_bridge() {
    let mut lab = Lab::new();
    let ask = json!({"match":ASK,"steps":[{"kind":"mcp_call","id":"read","tool":READ,
        "arguments":{"name":NAME},"send_meta_session":false,"reply":"{mcp_result}"}]});
    lab.start_with(json!({}), vec![ask]);
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Check the opening."));
    let (_, events) = lab.send(None, "opencode", &folder, ASK);
    let answer = text_of(&events);
    assert!(
        answer.contains("session") && !answer.contains("Check the opening."),
        "{answer}"
    );
}

#[test]
fn a_long_skill_fits_each_tool_reply_and_every_page_reads_the_same_version() {
    let mut lab = Lab::new();
    lab.start();
    let (_, folder) = lab.project("book");
    let pattern = "🔎é\"\\\t\r\n";
    let room = MAX_DEFINITION_BYTES - check("").len();
    let text = check(&(pattern.repeat(room / pattern.len()) + &"a".repeat(room % pattern.len())));
    assert_eq!(text.len(), MAX_DEFINITION_BYTES);
    let first = lab.save(SKILL, None, &text);
    let thread = lab.turn(None, "fixture", &folder);
    let mut args = json!({"name":NAME});
    let mut joined = String::new();
    for index in 0..10 {
        let (_, pages) = lab.read_skills(Some(&thread), &folder, std::slice::from_ref(&args));
        let page = &pages[0];
        let bytes = page.to_string().len();
        assert!(bytes <= 24_000, "A skill reply is {bytes} bytes");
        assert_eq!(page["path"], SKILL);
        let part = page["text"].as_str().unwrap();
        assert!(!part.is_empty());
        joined.push_str(part);
        if index == 0 {
            lab.save(SKILL, Some(&first), &check("Another version."));
        }
        let Some(next) = page.get("next") else { break };
        assert_eq!(next, joined.len());
        args["offset"] = next.clone();
    }
    assert!(joined == text);
    let middle = text.find('🔎').unwrap() + 1;
    let invalid = [json!(middle), json!(text.len() + 1), json!(-1), json!(0.5), json!(null)]
        .map(|offset| json!({"name":NAME,"offset":offset}));
    let (_, refused) = lab.read_skills(Some(&thread), &folder, &invalid);
    assert!(refused.iter().all(|answer| answer["error"].is_string()));
}

#[test]
fn an_earlier_list_in_history_cannot_authorize_reads_after_a_failed_start() {
    let mut lab = Lab::new();
    lab.start();
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Check examples."));
    let args = [json!({"name":NAME})];
    let (thread, original) = lab.read_skills(None, &folder, &args);
    assert_eq!(original, [json!({"path":SKILL,"text":check("Check examples.")})]);
    let head = lab.dir.0.join("lever-home/.crowbar-agent/.git/HEAD");
    let saved = fs::read(&head).unwrap();
    fs::write(&head, "damaged").unwrap();
    let (_, unavailable) = lab.read_skills(Some(&thread), &folder, &args);
    assert!(unavailable[0]["error"].as_str().unwrap().contains("this version"));
    lab.restart();
    let (_, withheld) = lab.read_skills(Some(&thread), &folder, &args);
    assert!(withheld[0]["error"].is_string());
    let started = lab.of(&thread)["started"].clone();
    assert_eq!(applying(&started), [(SKILL, "applies")]);
    assert_eq!(started["changed"], false);
    assert!(started["withheld"].as_str().unwrap().contains("personal skills"));
    fs::write(&head, saved).unwrap();
    let (_, after_repair) = lab.read_skills(Some(&thread), &folder, &args);
    assert_eq!(after_repair, withheld);
    assert_eq!(lab.of(&thread)["started"]["changed"], true);
    lab.restart();
    let (_, resumed) = lab.read_skills(Some(&thread), &folder, &args);
    assert_eq!(resumed, original);
    assert_eq!(lab.of(&thread)["started"]["changed"], false);
    assert_eq!(lab.codex_told(&thread).len(), 1);
}

#[test]
fn a_move_changes_which_skill_is_read_and_removing_an_override_reveals_the_broader_scope() {
    let mut lab = Lab::new();
    lab.start();
    let (book, folder) = lab.project("book");
    let (other, destination) = lab.project("other");
    let start = format!("project/{book}/skills/check/SKILL.md");
    let end = format!("project/{other}/skills/check/SKILL.md");
    let machine = "machine/desk/skills/check/SKILL.md";
    lab.save(machine, None, &check("On this machine."));
    lab.save(&start, None, &check("Book."));
    let latest = lab.save(&end, None, &check("Other."));
    let args = [json!({"name":NAME})];
    let (thread, before) = lab.read_skills(None, &folder, &args);
    assert_eq!(before, [json!({"path":start,"text":check("Book.")})]);
    lab.move_after_first_turn(&thread, (&book, &folder), (&other, &destination));
    assert!(
        lab.of(&thread)["capabilities"]["tools"]
            .as_array()
            .unwrap()
            .contains(&json!(READ))
    );
    let (_, moved) = lab.read_skills(Some(&thread), &destination, &args);
    assert_eq!(moved, [json!({"path":end,"text":check("Other.")})]);
    lab.remove(&end, &latest);
    let (_, kept) = lab.read_skills(Some(&thread), &destination, &args);
    assert_eq!(kept, moved);
    assert_eq!(lab.of(&thread)["started"]["changed"], true);
    lab.restart();
    let (_, next) = lab.read_skills(Some(&thread), &destination, &args);
    assert_eq!(next, [json!({"path":machine,"text":check("On this machine.")})]);
    assert_eq!(applying(&lab.of(&thread)["started"]), [(machine, "applies")]);
}

#[test]
fn personal_skills_are_withheld_on_a_harness_without_an_instruction_channel() {
    let mut lab = Lab::new();
    lab.start();
    let (_, folder) = lab.project("book");
    lab.save(SKILL, None, &check("Never include me."));
    let thread = lab.turn(None, "plain", &folder);
    let log = fs::read_to_string(lab.dir.0.join("plain.log")).unwrap();
    assert!(log.contains("session/prompt") && !log.contains(DESCRIPTION) && !log.contains("Never include me."));
    let seen = lab.of(&thread);
    assert_eq!(
        seen["started"]["withheld"],
        "Plain has no way to take instructions or personal skills from Lever."
    );
    assert_eq!(seen["started"]["changed"], false);
    assert!(!seen["capabilities"]["tools"].as_array().unwrap().contains(&json!(READ)));
}
