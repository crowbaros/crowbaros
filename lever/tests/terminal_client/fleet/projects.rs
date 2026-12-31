use super::*;
use serde_json::Value;

fn person(lab: &Lab) -> UnixStream {
    let mut control = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    control.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    write_framed(&mut control, &json!({"version":1}));
    assert_eq!(read_framed(&mut control)["version"], 1);
    control
}

pub(super) fn request(lab: &Lab, action: &Value) -> Value {
    let mut peer = person(lab);
    write_framed(&mut peer, action);
    read_framed(&mut peer)
}

pub(super) fn pair(owner: &Lab, visitor: &Lab) -> (String, String) {
    let mut a = person(owner);
    let mut b = person(visitor);
    write_framed(
        &mut a,
        &json!({"op":"fleet","action":"offer","name":"Writer","listen":"127.0.0.1:0"}),
    );
    let offer = read_framed(&mut a);
    write_framed(&mut a, &json!({"op":"fleet","action":"wait"}));
    write_framed(
        &mut b,
        &json!({"op":"fleet","action":"join","name":"Reader","address":offer["address"],"code":offer["code"]}),
    );
    let one = read_framed(&mut a);
    let two = read_framed(&mut b);
    assert_eq!(one["pair"]["local"], two["pair"]["peer"]);
    write_framed(&mut a, &json!({"op":"fleet","action":"confirm","pair":one["pair"]}));
    write_framed(&mut b, &json!({"op":"fleet","action":"confirm","pair":two["pair"]}));
    assert_eq!(read_framed(&mut a)["result"], "paired");
    assert_eq!(read_framed(&mut b)["result"], "paired");
    (
        one["pair"]["local"]["id"].as_str().unwrap().into(),
        two["pair"]["local"]["id"].as_str().unwrap().into(),
    )
}

pub(super) fn project(lab: &Lab, folder: &str) -> String {
    let folder = lab.directory.join("home").join(folder);
    fs::create_dir_all(&folder).unwrap();
    let opened = request(lab, &json!({"op":"open-project","path":folder}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    opened["project"].as_str().unwrap().into()
}

pub(super) fn works(lab: &Lab, args: &[&str]) -> String {
    let result = lab.run(args, "");
    assert_eq!(result.status, 0, "{result:?}");
    result.out
}

pub(super) fn route(owner: &Lab, peer: &str, there: &str) -> (Running, String) {
    let sharing = Running::start(owner.agent(&["fleet", "share-project", peer, there, "127.0.0.1:0"]));
    sharing.wait_for_err("Ctrl+C closes this route.");
    let output = sharing.err.lock().unwrap().clone();
    let address = output
        .split_once(" at ")
        .unwrap()
        .1
        .split_once(". This peer")
        .unwrap()
        .0;
    assert!(address.starts_with("127.0.0.1:"));
    (sharing, address.to_owned())
}

pub(super) fn review_in_terminal(visitor: &Lab, args: &[&str], queued: &[u8], answer: &[u8]) -> String {
    let (mut keys, screen) = terminal();
    keys.write_all(queued).unwrap();
    let mut child = visitor
        .agent(args)
        .stdin(screen.try_clone().unwrap())
        .stdout(screen.try_clone().unwrap())
        .stderr(screen)
        .spawn()
        .unwrap();
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Type yes to confirm: ");
    let text = String::from_utf8(shown).unwrap();
    keys.write_all(answer).unwrap();
    assert_eq!(child.wait().unwrap().success(), answer == b"yes\n", "{text}");
    text
}

fn connect(owner: &Lab, visitor: &Lab, here: &str, there: &str) -> (Running, String) {
    let (id, peer) = pair(owner, visitor);
    let (sharing, address) = route(owner, &peer, there);
    let inspected = works(visitor, &["fleet", "inspect", &id, &address]);
    assert!(inspected.contains(there));
    let args = ["fleet", "link", here, &id, &address, there];
    let review = review_in_terminal(visitor, &args, b"", b"yes\n");
    assert!(
        review.contains(here) && review.contains(there) && review.contains("Folder ID"),
        "{review}"
    );
    (sharing, id)
}

#[test]
fn a_piped_yes_cannot_link_an_unreviewed_folder() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Book");
    let here = project(&visitor, "Notes");
    let (id, peer) = pair(&owner, &visitor);
    let (mut sharing, address) = route(&owner, &peer, &there);
    let (answer, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"yes\n").unwrap();
    drop(writer);
    let result = Ran::of(
        visitor
            .agent(&["fleet", "link", &here, &id, &address, &there])
            .stdin(answer)
            .output()
            .unwrap(),
    );
    assert_ne!(result.status, 0, "{result:?}");
    assert!(result.err.contains("terminal"), "{result:?}");
    assert!(works(&visitor, &["fleet", "links", &here]).contains("No linked projects"));
    sharing.child.kill().unwrap();
    sharing.ended();
}

#[test]
fn linking_after_recovery_requires_review_of_the_final_folder_even_with_the_same_project_id_and_path() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Book");
    let here = project(&visitor, "Notes");
    let (id, peer) = pair(&owner, &visitor);
    let (mut sharing, address) = route(&owner, &peer, &there);
    let reviewed = works(&visitor, &["fleet", "inspect", &id, &address]);
    assert!(reviewed.contains(&there));
    sharing.child.kill().unwrap();
    sharing.ended();
    let folder = owner.directory.join("home/Book");
    let inspect = json!({"op":"list-dirs","path":folder,"exact":true});
    let original = request(&owner, &inspect);
    fs::rename(&folder, owner.directory.join("home/Previous")).unwrap();
    fs::create_dir(&folder).unwrap();
    let replacement = request(&owner, &inspect);
    assert_ne!(original["identity"], replacement["identity"]);
    let recovered = request(
        &owner,
        &json!({
            "op":"recover-project-folder","project":there,"path":folder,"identity":original["identity"],
            "action":{"kind":"change","path":folder,"identity":replacement["identity"]}
        }),
    );
    assert_eq!(recovered["reply"], "project-saved", "{recovered}");
    assert_eq!(recovered["project"], there);
    let (mut sharing, address) = route(&owner, &peer, &there);
    let args = ["fleet", "link", &here, &id, &address, &there];
    for answer in [b"no\n".as_slice(), b"\x04"] {
        let declined = review_in_terminal(&visitor, &args, b"yes\n", answer);
        assert!(
            declined.contains(&id) && declined.contains(folder.to_str().unwrap()) && declined.contains(&there),
            "{declined}"
        );
        let identity = |out: &str| {
            out.lines()
                .find(|line| line.starts_with("Folder ID"))
                .unwrap()
                .to_owned()
        };
        assert_ne!(identity(&reviewed), identity(&declined));
        assert!(works(&visitor, &["fleet", "links", &here]).contains("No linked projects"));
    }
    review_in_terminal(&visitor, &args, b"no\n", b"yes\n");
    assert!(works(&visitor, &["fleet", "links", &here]).contains(&there));
    sharing.child.kill().unwrap();
    sharing.ended();
}

#[test]
fn the_terminal_returns_to_the_verified_owner_and_reports_an_incomplete_offline_search() {
    let step = json!({"steps":[{"kind":"text","text":"Read "},{"kind":"text","text":"{prompt}"}]});
    let owner = Lab::with_script(
        json!({"models":[{"id":"writer","name":"Writer","efforts":["high"]}],"default_model":"writer","modes":true,"turns":[step,step]}),
    );
    let mut visitor = Lab::empty();
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Manuscript");
    let here = project(&visitor, "Drafts");
    let (mut sharing, id) = connect(&owner, &visitor, &here, &there);
    let first = works(&visitor, &["fleet", "launch", &here, &id, "page-1", "First pass"]);
    assert!(
        first.contains("Accepted page-1") && first.contains(&id) && first.contains("Manuscript"),
        "{first}"
    );
    let thread = first
        .split_once("Accepted page-1  Thread ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    let record = || request(&owner, &json!({"op":"resume","thread":thread}));
    super::super::wait_for("the first turn", || record()["turns"][0]["state"] == "done");
    let db = rusqlite::Connection::open(super::super::database_in(&owner.state())).unwrap();
    db.execute(
        "INSERT INTO subagents(id,thread_id,turn_number,harness_instance,harness_session_id,title,state,created_at,seq)
         VALUES('sub',?1,1,'fixture','sub-session','Check','working',1,1)",
        [thread],
    )
    .unwrap();
    let working = works(&visitor, &["fleet", "open", &here, &id, thread]);
    assert!(
        working.contains("working")
            && working.contains("Shared messages appear when work ends.")
            && !working.contains("First pass"),
        "{working}"
    );
    db.execute("UPDATE subagents SET state='done',ended_at=2 WHERE id='sub'", [])
        .unwrap();
    drop(db);
    let opened = works(&visitor, &["fleet", "open", &here, &id, thread]);
    assert!(
        opened.contains("Read First pass") && opened.contains(thread) && opened.contains(&id),
        "{opened}"
    );
    let second = works(
        &visitor,
        &["fleet", "reply", &here, &id, thread, "page-2", "Second pass"],
    );
    assert!(second.contains(&format!("Thread {thread}  Turn 2")), "{second}");
    super::super::wait_for("the second turn", || record()["turns"][1]["state"] == "done");
    assert!(works(&visitor, &["fleet", "threads", &here, &id, "second pass"]).contains(thread));
    assert!(works(&visitor, &["fleet", "resolve", &here, &id, "page-1"]).contains(thread));
    assert_eq!(record()["turns"].as_array().unwrap().len(), 2);
    sharing.child.kill().unwrap();
    sharing.ended();
    let results = visitor.run(&["fleet", "threads", &here, &id, "First pass"], "");
    assert_ne!(results.status, 0);
    assert!(results.err.contains("incomplete"), "{results:?}");
    let missing = visitor.run(&["fleet", "launch", &here, &id, "page-3", "No fallback"], "");
    assert_ne!(missing.status, 0);
    let uncertain = visitor.run(&["fleet", "resolve", &here, &id, "page-2"], "");
    assert_ne!(uncertain.status, 0);
    assert!(
        uncertain.err.contains("may still")
            && uncertain.err.contains("fleet resolve")
            && uncertain.err.contains("page-2"),
        "{uncertain:?}"
    );
    assert!(works(&visitor, &["fleet", "links", &here]).contains(&there));
    works(&visitor, &["fleet", "unlink", &here, &id]);
    assert_eq!(request(&visitor, &json!({"op":"list"}))["threads"], json!([]));
    assert_eq!(record()["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn an_explicit_home_revision_carries_project_definitions_but_never_command_trust() {
    let mut owner = Lab::empty();
    let mut visitor = Lab::empty();
    owner.start_lever(uid(), None);
    visitor.start_lever(uid(), None);
    let there = project(&owner, "Manuscript");
    let here = project(&visitor, "Drafts");
    let (mut sharing, id) = connect(&owner, &visitor, &here, &there);
    let setup = json!({"op":"update-project","project":there,"name":"Book","pinned":true,"icon":"pencil",
        "scripts":[{"id":"check","name":"Check","command":"make check","run_on_copy_create":true},
                   {"id":"private","name":"Only here","command":"echo /private/example"}]});
    assert_eq!(request(&owner, &setup)["reply"], "project-updated");
    let instruction = format!("project/{there}/instructions/style.md");
    let skill = format!("project/{there}/skills/check/SKILL.md");
    let role = format!("project/{there}/roles/reviewer.md");
    let team = format!("project/{there}/teams/proof.json");
    let instructions = "Check each reference against the bibliography.";
    let members = r#"{"members":[{"role":"reviewer"},{"role":"researcher"}]}"#;
    let profile = format!("project/{there}/project.json");
    for (path, text) in [
        (&instruction, "Use short headings."),
        (&role, instructions),
        (&team, members),
        (
            &skill,
            "---\nname: check\ndescription: Check the text.\n---\nRead the last page.\n",
        ),
    ] {
        let edit = owner.run(&["home", "edit", path], text);
        assert_eq!(edit.status, 0, "{edit:?}");
    }
    assert_ne!(
        owner
            .run(&["fleet", "save-project", &there, "--action", "private"], "")
            .status,
        0
    );
    works(&owner, &["fleet", "save-project", &there, "--action", "check"]);
    for path in [&instruction, &skill, &role, &team, &profile] {
        let text = works(&owner, &["home", "read", path]);
        assert!(!text.contains("private") && !text.contains("run_on_copy_create") && !text.contains("Manuscript"));
        let saved = visitor.run(&["home", "edit", path], &text);
        assert_eq!(saved.status, 0, "{saved:?}");
    }
    let before = request(&visitor, &json!({"op":"list-projects"}));
    assert_eq!(before["projects"][0]["name"], "Drafts");
    let revision = serde_json::from_str::<Value>(&works(&visitor, &["home", "list", "--json"])).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    works(&visitor, &["fleet", "use-project", &here, &id, &revision]);
    let after = request(&visitor, &json!({"op":"list-projects"}));
    let p = &after["projects"][0];
    assert_eq!(p["name"], "Book");
    assert_eq!(p["id"], here);
    assert_eq!(p["path"], before["projects"][0]["path"]);
    assert_eq!(p["pinned"], true);
    assert_eq!(p["scripts"][0]["command"], "make check");
    assert_eq!(p["scripts"][0]["run_on_copy_create"], false);
    assert_eq!(p["trusted_setup"], before["projects"][0]["trusted_setup"]);
    let resolved = works(&visitor, &["home", "resolve", "--project", &here]);
    assert!(resolved.contains(&format!("project/{here}/instructions/style.md")));
    assert!(resolved.contains(&format!("project/{here}/skills/check/SKILL.md")));
    for (suffix, contents) in [("roles/reviewer.md", instructions), ("teams/proof.json", members)] {
        let path = format!("project/{here}/{suffix}");
        assert!(resolved.contains(&path));
        assert_eq!(works(&visitor, &["home", "read", &path]).trim_end(), contents);
    }
    assert_eq!(request(&visitor, &json!({"op":"list"}))["threads"], json!([]));
    assert!(visitor.rpc_messages().is_empty() && owner.rpc_messages().is_empty());
    sharing.child.kill().unwrap();
    sharing.ended();
}
