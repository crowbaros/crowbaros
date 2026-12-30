use super::projects::{pair, project, request, review_in_terminal, route, works};
use super::*;
use serde_json::Value;
use std::process::Child;

const STYLE: &str = "global/instructions/style.md";
const CHECK: &str = "harness/fixture/instructions/check.md";
const CHOICE: &str = "Type yes, skip or cancel: ";

struct Review {
    keys: fs::File,
    child: Child,
    unread: Vec<u8>,
}

impl Review {
    fn open(lab: &Lab, args: &[&str]) -> Self {
        let (mut keys, screen) = terminal();
        keys.write_all(b"yes\n").unwrap();
        let child = lab
            .agent(args)
            .stdin(screen.try_clone().unwrap())
            .stdout(screen.try_clone().unwrap())
            .stderr(screen)
            .spawn()
            .unwrap();
        Self {
            keys,
            child,
            unread: Vec::new(),
        }
    }

    fn until(&mut self, prompt: &str) -> String {
        screen_until(&mut self.keys, &mut self.unread, prompt);
        let end = self
            .unread
            .windows(prompt.len())
            .position(|bytes| bytes == prompt.as_bytes())
            .unwrap()
            + prompt.len();
        String::from_utf8(self.unread.drain(..end).collect()).unwrap()
    }

    fn command(&mut self, action: &str) -> String {
        self.until(&format!("crowbar-agent fleet {action} "));
        format!("fleet {action} {}", self.until("\n").trim_end())
    }

    fn answer(&mut self, answer: &str) {
        self.keys.write_all(answer.as_bytes()).unwrap();
    }

    fn share(owner: &Lab, args: &[&str], expected: &str) -> (Self, String) {
        let mut route = Self::open(owner, args);
        let shown = route.until("Type yes to confirm: ");
        assert!(shown.contains(expected) && shown.contains(args[2]), "{shown}");
        route.answer("yes\n");
        let text = route.until("Ctrl+C closes this route.");
        let address = text
            .split_once("Sharing definitions at ")
            .unwrap()
            .1
            .split_once(". Ctrl+C")
            .unwrap()
            .0;
        (route, address.to_owned())
    }
}

impl Drop for Review {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn edit(lab: &Lab, path: &str, text: &str) {
    let saved = lab.run(&["home", "edit", path], text);
    assert_eq!(saved.status, 0, "{saved:?}");
}

fn catalog(lab: &Lab) -> Value {
    serde_json::from_str(&works(lab, &["home", "list", "--json"])).unwrap()
}

fn linked(owner: &Lab, visitor: &Lab, here: &str, there: &str) -> (String, String) {
    let (id, peer) = pair(owner, visitor);
    let (mut project_route, address) = route(owner, &peer, there);
    review_in_terminal(visitor, &["fleet", "link", here, &id, &address, there], b"", b"yes\n");
    project_route.child.kill().unwrap();
    project_route.ended();
    (id, peer)
}

#[test]
fn review_needs_a_fresh_choice_for_each_path_and_a_saved_removal() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    for lab in [&mut owner, &mut visitor] {
        fs::create_dir(lab.directory.join("home")).unwrap();
        lab.start_lever(uid(), None);
    }
    edit(&owner, STYLE, "Use headings.\n");
    edit(&owner, CHECK, "Check the title.\n");
    edit(&visitor, STYLE, "Keep the old heading.\n");
    let (id, peer) = pair(&owner, &visitor);
    let share = ["fleet", "share-home", &peer, "127.0.0.1:0", STYLE, CHECK];
    let piped = owner.run(&share, "yes\n");
    assert!(piped.status != 0 && piped.err.contains("terminal"), "{piped:?}");
    let mut declined = Review::open(&owner, &share);
    assert!(declined.until("Type yes to confirm: ").contains("Use headings."));
    declined.answer("no\n");
    assert!(!declined.child.wait().unwrap().success());
    let (sharing, address) = Review::share(&owner, &share, "Check the title.");
    let listed = works(&visitor, &["fleet", "inspect-home", &id, &address]);
    assert!(listed.contains(&id) && listed.contains(CHECK) && !listed.contains("Check the title."));
    let sync = ["fleet", "sync-home", &id, &address];
    let piped = visitor.run(&sync, "yes\nyes\n");
    assert!(piped.status != 0 && piped.err.contains("terminal"), "{piped:?}");
    let before = catalog(&visitor);
    let mut review = Review::open(&visitor, &sync);
    let conflict = review.until(CHOICE);
    for expected in [
        "Conflict",
        "Replace",
        STYLE,
        "Keep the old heading.",
        "Use headings.",
        &id,
    ] {
        assert!(conflict.contains(expected), "{conflict}");
    }
    review.answer("skip\nyes\n");
    let create = review.until(CHOICE);
    assert!(create.contains("Create") && create.contains(CHECK), "{create}");
    review.answer("cancel\n");
    assert!(!review.child.wait().unwrap().success());
    assert_eq!(before, catalog(&visitor));
    let mut review = Review::open(&visitor, &sync);
    review.until(CHOICE);
    review.answer("yes\n");
    assert!(review.until(CHOICE).contains(&format!("Saved {STYLE}")));
    review.answer("\u{4}");
    assert!(!review.child.wait().unwrap().success());
    assert_eq!(works(&visitor, &["home", "read", STYLE]), "Use headings.\n");
    assert_eq!(catalog(&visitor)["paths"], json!([STYLE]));
    let mut review = Review::open(&visitor, &sync);
    assert!(review.until(CHOICE).contains("Already the same"));
    review.answer("yes\n");
    assert!(review.child.wait().unwrap().success());
    assert_eq!(works(&visitor, &["home", "read", CHECK]), "Check the title.\n");
    drop(sharing);
    let tip = catalog(&owner);
    works(
        &owner,
        &["home", "remove", STYLE, "--expect", tip["revision"].as_str().unwrap()],
    );
    let remove = ["fleet", "share-home", &peer, "127.0.0.1:0", "--removed", STYLE];
    let (_sharing, address) = Review::share(&owner, &remove, "Removed");
    let mut review = Review::open(&visitor, &["fleet", "sync-home", &id, &address, STYLE]);
    let shown = review.until(CHOICE);
    assert!(
        shown.contains(&format!("Remove {STYLE}")) && shown.contains("Use headings."),
        "{shown}"
    );
    review.answer("yes\n");
    assert!(review.child.wait().unwrap().success());
    assert_eq!(catalog(&visitor)["paths"], json!([CHECK]));
    assert!(visitor.rpc_messages().is_empty() && owner.rpc_messages().is_empty());
}

#[test]
fn a_project_offer_prints_a_sync_command_that_reviews_the_exact_text_on_both_machines() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Book");
    let here = project(&visitor, "Drafts");
    let (id, peer) = linked(&owner, &visitor, &here, &there);
    let path = format!("project/{there}/instructions/style.md");
    let text = "Don't use \"force\".\tUse a\\b.";
    edit(&owner, &path, text);
    let skill = format!("project/{there}/skills/check/SKILL.md");
    edit(
        &owner,
        &skill,
        "---\nname: check\ndescription: Review the text.\n---\nCheck each link.",
    );
    let (mut sharing, address) = Review::share(
        &owner,
        &["fleet", "share-home", &peer, "127.0.0.1:0", &path, &skill],
        &path,
    );
    let suggested = sharing.command("sync-home");
    assert_eq!(suggested, format!("fleet sync-home {id} {address} --project LOCAL"));
    let command = suggested.replace(" LOCAL", &format!(" {here}"));
    let mut review = Review::open(&visitor, &command.split_whitespace().collect::<Vec<_>>());
    let preview = review.until(CHOICE);
    assert!(preview.contains(text), "{preview}");
    review.answer("skip\n");
    let preview = review.until(CHOICE);
    for expected in [
        skill.as_str(),
        &format!("project/{here}/skills/check/SKILL.md"),
        "Check each link.",
        "grants no new access",
    ] {
        assert!(preview.contains(expected), "{preview}");
    }
    review.answer("skip\n");
    assert!(review.child.wait().unwrap().success());
    assert_eq!(catalog(&visitor)["paths"], json!([]));
}

#[test]
fn a_terminal_review_keeps_printable_quotes_tabs_and_backslashes() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    fs::create_dir(owner.directory.join("home")).unwrap();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let (id, peer) = pair(&owner, &visitor);
    let text = "Don't use \"force\".\tUse a\\b and \\r.";
    edit(&owner, STYLE, &format!("{text}\r\n"));
    let shown = format!("{text}⟦CR⟧");
    let (mut sharing, address) = Review::share(&owner, &["fleet", "share-home", &peer, "127.0.0.1:0", STYLE], &shown);
    assert_eq!(sharing.command("sync-home"), format!("fleet sync-home {id} {address}"));
    let mut review = Review::open(&visitor, &["fleet", "sync-home", &id, &address]);
    assert!(review.until(CHOICE).contains(&shown));
    review.answer("skip\n");
    assert!(review.child.wait().unwrap().success());
}

#[test]
fn a_mixed_offer_checks_the_receiving_project_before_the_first_global_choice() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Book");
    let here = project(&visitor, "Drafts");
    let (id, peer) = linked(&owner, &visitor, &here, &there);
    let path = format!("project/{there}/instructions/style.md");
    edit(&owner, STYLE, "Global definitions.");
    edit(&owner, &path, "Project definitions.");
    let (_sharing, address) = Review::share(
        &owner,
        &["fleet", "share-home", &peer, "127.0.0.1:0", STYLE, &path],
        &path,
    );
    let preview = request(&visitor, &json!({"op":"preview-project-archive","project":here}));
    let archived = request(
        &visitor,
        &json!({"op":"archive-project","project":here,"revision":preview["revision"]}),
    );
    assert_eq!(archived["reply"], "project-archived", "{archived}");
    assert!(works(&visitor, &["fleet", "links", &here]).contains(&id));
    let mut review = Review::open(&visitor, &["fleet", "sync-home", &id, &address, "--project", &here]);
    let text = review.until("Choose an available project");
    assert!(!text.contains(CHOICE), "{text}");
    assert!(!review.child.wait().unwrap().success());
    assert_eq!(catalog(&visitor)["paths"], json!([]));
}

#[test]
fn reviewed_project_preferences_have_a_separate_local_step_that_carries_no_trust() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Book");
    let here = project(&visitor, "Drafts");
    let setup = json!({"op":"update-project","project":there,"name":"Book","pinned":true,"icon":"pencil",
        "scripts":[{"id":"check","name":"Check","command":"make check","run_on_copy_create":true}]});
    assert_eq!(request(&owner, &setup)["reply"], "project-updated");
    let own_action = json!({"op":"update-project","project":here,
        "scripts":[{"id":"prepare","name":"Prepare","command":"make prepare","run_on_copy_create":true}]});
    assert_eq!(request(&visitor, &own_action)["reply"], "project-updated");
    works(&owner, &["fleet", "save-project", &there, "--action", "check"]);
    let (id, peer) = linked(&owner, &visitor, &here, &there);
    let source = format!("project/{there}/project.json");
    let target = format!("project/{here}/project.json");
    let style = format!("project/{there}/instructions/style.md");
    let mapped = format!("project/{here}/instructions/style.md");
    edit(&owner, &style, "Check the headings.");
    let before = request(&visitor, &json!({"op":"list-projects"}));
    let (mut sharing, address) = Review::share(
        &owner,
        &["fleet", "share-home", &peer, "127.0.0.1:0", &source, &style],
        "\"name\": \"Book\"",
    );
    assert_eq!(catalog(&visitor)["paths"], json!([]));
    let suggested = sharing.command("sync-home");
    assert_eq!(suggested, format!("fleet sync-home {id} {address} --project LOCAL"));
    let command = suggested.replace(" LOCAL", &format!(" {here}"));
    let mut review = Review::open(&visitor, &command.split_whitespace().collect::<Vec<_>>());
    let text = review.until(CHOICE);
    assert!(
        text.contains(&source) && text.contains(&target) && text.contains("separate step"),
        "{text}"
    );
    assert!(text.contains("make check") && !text.contains("run_on_copy_create"));
    review.answer("yes\n");
    let next = review.until(CHOICE);
    assert!(next.contains(&mapped) && !next.contains("fleet use-project"), "{next}");
    review.answer("yes\n");
    let apply = review.command("use-project");
    assert!(review.child.wait().unwrap().success());
    let tip = catalog(&visitor);
    let paths = tip["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths.contains(&json!(target)) && paths.contains(&json!(mapped)));
    assert_eq!(request(&visitor, &json!({"op":"list-projects"})), before);
    assert_eq!(
        apply,
        format!(
            "fleet use-project {here} {id} {} --from-local",
            tip["revision"].as_str().unwrap()
        )
    );
    works(&visitor, &apply.split_whitespace().collect::<Vec<_>>());
    assert!(text.contains("\"name\": \"Book\""), "{text}");
    let after = request(&visitor, &json!({"op":"list-projects"}));
    let local = &after["projects"][0];
    assert_eq!(local["id"], here);
    for field in ["path", "folders", "defaults", "trusted_setup"] {
        assert_eq!(local[field], before["projects"][0][field]);
    }
    assert_eq!(local["name"], "Book");
    assert_eq!(local["scripts"][0], before["projects"][0]["scripts"][0]);
    assert_eq!(local["scripts"][1]["command"], "make check");
    assert_eq!(local["scripts"][1]["run_on_copy_create"], false);
    assert!(visitor.rpc_messages().is_empty() && owner.rpc_messages().is_empty());
}
