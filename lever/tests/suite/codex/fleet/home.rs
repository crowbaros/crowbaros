use super::*;
use crowbar_protocol::lever::{
    DefinitionPath, FleetHomeCall, FleetHomeReport, HomeFile, HomeOffer, HomeReview, HomeSelection, LinkedGoalTask,
    LinkedProjectRequest, PairedThreadsReply, PairedThreadsRequest, ReviewHome, SharedDefinition,
};
use std::fs;

const STYLE: &str = "global/instructions/style.md";
const PERSONAL: &str = "machine/desk/instructions/style.md";
const SKILL: &str = "harness/fixture/skills/style/SKILL.md";
const CHECK: &str = "---\nname: style\ndescription: Check the text.\n---\nReview the headings.\n";

struct Machines {
    owner: RunningLever,
    reader: RunningLever,
    pair: FleetPair,
    a: TempDir,
    b: TempDir,
}

impl Machines {
    fn new() -> Self {
        let a = TempDir::new();
        let b = TempDir::new();
        for dir in [&a, &b] {
            fs::create_dir(dir.0.join("lever-home")).unwrap();
        }
        let owner = start(&a.0);
        let reader = start(&b.0);
        let pair = pair_machines(&owner, &reader);
        Self {
            owner,
            reader,
            pair,
            a,
            b,
        }
    }

    fn sharing(&self, selection: HomeSelection) -> FleetRequest {
        FleetRequest::ShareHome {
            pair: self.pair.clone(),
            listen: loopback(),
            selection,
        }
    }

    fn share(&self, selection: HomeSelection) -> (UnixStream, HomeOffer, FleetDestination) {
        let mut person = handshake(&self.owner.person);
        let FleetReply::SharingHome { offer, address } = request(&mut person, self.sharing(selection.clone())) else {
            panic!("missing home route")
        };
        assert_eq!(offer.owner, self.pair);
        assert_eq!(offer.selection, selection);
        write(&mut person, FleetRequest::Wait {});
        let remote = FleetDestination {
            pair: self.pair.reversed(),
            address,
        };
        let FleetReport::Home(report) = report(&self.reader, &remote, inspect()) else {
            panic!("missing offer")
        };
        assert_eq!(*report, FleetHomeReport::Offered((*offer).clone()));
        (person, *offer, remote)
    }

    fn preview(&self, query: &ReviewHome) -> (UnixStream, HomeReview) {
        let mut peer = handshake(&self.reader.person);
        let FleetReply::HomeReview(review) = request(&mut peer, FleetRequest::ReviewHome(Box::new(query.clone())))
        else {
            panic!("missing review")
        };
        assert!(review.answers(query));
        (peer, *review)
    }
}

fn inspect() -> FleetCall {
    FleetCall::Home(FleetHomeCall::Inspect {})
}

fn home(lever: &RunningLever, mut args: Value) -> Value {
    args["op"] = json!("agent-home");
    call(&mut handshake(&lever.person), args)
}

fn catalog(lever: &RunningLever) -> Value {
    home(lever, json!({"action":"list"}))
}

fn save(lever: &RunningLever, path: &str, text: &str, expected: Option<&str>) -> String {
    let saved = home(
        lever,
        json!({"action":"edit","path":path,"text":text,"expected":expected}),
    );
    assert_eq!(saved["result"], "saved", "{saved}");
    saved["revision"].as_str().unwrap().into()
}

fn contents(lever: &RunningLever, path: &str) -> Value {
    home(lever, json!({"action":"read","path":path}))["text"].take()
}

fn selection(revision: &str, paths: &[&str]) -> HomeSelection {
    HomeSelection {
        revision: revision.to_owned(),
        definitions: paths
            .iter()
            .map(|raw| SharedDefinition {
                path: DefinitionPath::try_from((*raw).to_owned()).unwrap(),
                removed_at: None,
            })
            .collect(),
    }
}

fn review_file(remote: &FleetDestination, offer: &HomeOffer, raw: &str) -> ReviewHome {
    ReviewHome {
        destination: remote.clone(),
        file: HomeFile {
            offer: offer.clone(),
            path: DefinitionPath::try_from(raw.to_owned()).unwrap(),
        },
        link: None,
    }
}

fn apply(peer: &mut UnixStream, review: &HomeReview) -> Value {
    call(
        peer,
        json!({"op":"fleet","action":"apply-home","confirmation":review.confirmation}),
    )
}

#[test]
fn only_the_selected_saved_bytes_arrive_after_review_on_the_same_person_connection() {
    let mut m = Machines::new();
    let prior = save(&m.owner, STYLE, "Earlier private wording", None);
    save(&m.owner, PERSONAL, "Unselected", None);
    let mut text = format!("{}🦀", "\\".repeat(16_383));
    text.push_str(&"\"".repeat(65_536 - text.len()));
    let revision = save(&m.owner, STYLE, &text, Some(&prior));
    let root = m.a.0.join("lever-home/.crowbar-agent");
    fs::write(root.join(STYLE), "Uncommitted").unwrap();
    fs::write(root.join(".env"), "Out of scope").unwrap();
    let shared = selection(&revision, &[STYLE]);
    rejected(&mut handshake(&m.owner.surface), m.sharing(shared.clone()));
    let (_control, offer, remote) = m.share(shared);
    assert_eq!(
        report(&m.reader, &remote, FleetCall::Pending {}),
        FleetReport::VerificationOnly {}
    );
    assert_eq!(
        report(&m.reader, &remote, FleetCall::Verify {}),
        FleetReport::Verified {}
    );
    let mut other = handshake(&m.reader.person);
    let wrong = review_file(&remote, &offer, PERSONAL);
    rejected(&mut other, FleetRequest::ReviewHome(Box::new(wrong)));
    let query = review_file(&remote, &offer, STYLE);
    rejected(
        &mut handshake(&m.reader.surface),
        FleetRequest::ReviewHome(Box::new(query.clone())),
    );
    rejected(
        &mut other,
        contact(
            &remote,
            FleetCall::Home(FleetHomeCall::Read {
                file: Box::new(query.file.clone()),
                offset: 0,
            }),
        ),
    );
    let (mut peer, review) = m.preview(&query);
    assert_eq!(review.incoming.as_ref(), Some(&text));
    assert!(review.local_text.is_none());
    assert!(review.local_revision.is_none());
    assert_eq!(apply(&mut other, &review)["reply"], "error");
    assert_eq!(request(&mut peer, FleetRequest::Cancel {}), FleetReply::Cancelled {});
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    let (mut peer, newer) = m.preview(&query);
    assert_ne!(newer.confirmation, review.confirmation);
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(catalog(&m.reader)["revision"], Value::Null);
    assert!(!m.b.0.join("lever-home/.crowbar-agent").exists());
    let (mut peer, accepted) = m.preview(&query);
    let saved = apply(&mut peer, &accepted);
    assert_eq!(saved["result"], "saved", "{saved}");
    assert_eq!(saved["path"], STYLE);
    assert_eq!(apply(&mut peer, &accepted)["reply"], "error");
    assert_eq!(catalog(&m.reader)["paths"], json!([STYLE]));
    assert_eq!(contents(&m.reader, STYLE), text);
    assert_eq!(fs::read_to_string(root.join(STYLE)).unwrap(), "Uncommitted");
    let (mut peer, same) = m.preview(&query);
    assert_eq!(same.incoming, same.local_text);
    assert_eq!(apply(&mut peer, &same)["reply"], "error");
    m.reader.kill_and_wait();
    let again = start(&m.b.0);
    let history = home(&again, json!({"action":"history","path":STYLE}));
    assert_eq!(history["versions"].as_array().unwrap().len(), 1);
    assert_eq!(history["versions"][0]["revision"], saved["revision"]);
    assert_eq!(contents(&again, STYLE), text);
    assert!(!again.log_text().contains("Earlier private wording"));
    assert!(!m.b.0.join("lever-home/.crowbar-agent/.env").exists());
}

#[test]
fn a_review_cannot_replace_a_later_saved_or_dirty_edit_and_preserves_other_scopes() {
    let m = Machines::new();
    save(&m.owner, PERSONAL, "Only on desk", None);
    save(&m.owner, SKILL, CHECK, None);
    let revision = save(&m.owner, STYLE, "Incoming", None);
    let old = save(&m.reader, STYLE, "Here", None);
    let (_control, offer, remote) = m.share(selection(&revision, &[STYLE, PERSONAL, SKILL]));
    let global = review_file(&remote, &offer, STYLE);
    let (mut peer, review) = m.preview(&global);
    assert_eq!(review.local_text.as_deref(), Some("Here"));
    assert_eq!(review.incoming.as_deref(), Some("Incoming"));
    let newer = save(&m.reader, STYLE, "Later", Some(&old));
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(contents(&m.reader, STYLE), "Later");
    let (mut peer, review) = m.preview(&global);
    let working = m.b.0.join("lever-home/.crowbar-agent").join(STYLE);
    fs::write(&working, "Draft").unwrap();
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(fs::read_to_string(&working).unwrap(), "Draft");
    assert_eq!(catalog(&m.reader)["revision"], newer);
    fs::write(working, "Later").unwrap();
    let (mut peer, review) = m.preview(&global);
    for path in [PERSONAL, SKILL] {
        let (mut scoped, edit) = m.preview(&review_file(&remote, &offer, path));
        assert_eq!(apply(&mut scoped, &edit)["result"], "saved");
    }
    assert_eq!(apply(&mut peer, &review)["result"], "saved");
    let resolved = |machine, harness| {
        home(
            &m.reader,
            json!({"action":"resolve","context":{"machine":machine,"harness":harness}}),
        )["definitions"]
            .take()
    };
    let desk = resolved("desk", "fixture");
    assert_eq!(desk[0]["selected"], PERSONAL);
    assert_eq!(desk[0]["shadowed"][0]["path"], STYLE);
    assert_eq!(desk[0]["shadowed"][0]["conflict"], true);
    assert_eq!(desk[1]["selected"], SKILL);
    assert_eq!(contents(&m.reader, SKILL), CHECK);
    assert_eq!(resolved("other", "other"), json!([{"selected":STYLE,"shadowed":[]}]));
    assert_eq!(contents(&m.reader, STYLE), "Incoming");
}

#[test]
fn a_reviewed_personal_skill_reaches_local_guidance_only_after_saving() {
    let m = Machines::new();
    let project = projects::project(&m.reader, &m.b.0.join("book"), None);
    let applies = || {
        let guidance = call(
            &mut handshake(&m.reader.person),
            json!({"op":"guidance","project":project}),
        );
        assert_eq!(guidance["reply"], "guidance", "{guidance}");
        assert!(!guidance.to_string().contains("Review the headings."));
        let fixture = guidance["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["instance"] == "fixture")
            .unwrap();
        fixture["instructions"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["path"] == SKILL && s["state"] == "applies")
    };
    let revision = save(&m.owner, SKILL, CHECK, None);
    let (_control, offer, remote) = m.share(selection(&revision, &[SKILL]));
    let (mut peer, review) = m.preview(&review_file(&remote, &offer, SKILL));
    assert_eq!(review.incoming.as_deref(), Some(CHECK));
    assert!(!applies());
    assert_eq!(apply(&mut peer, &review)["result"], "saved");
    assert!(applies());
}

#[test]
fn removal_needs_a_recorded_deletion_and_keeps_the_local_version_recoverable() {
    let m = Machines::new();
    let there = save(&m.owner, STYLE, "Only the old owner text", None);
    let here = save(&m.reader, STYLE, "Only the local text", None);
    let removed = home(&m.owner, json!({"action":"remove","path":STYLE,"expected":there}));
    let at = removed["revision"].as_str().unwrap();
    let tip = save(&m.owner, PERSONAL, "Keep this", None);
    let mut person = handshake(&m.owner.person);
    for (path, proof) in [
        (STYLE, None),
        (STYLE, Some(&there[..])),
        (STYLE, Some(&tip[..])),
        (PERSONAL, Some(at)),
        (SKILL, Some(at)),
    ] {
        let mut bad = selection(&tip, &[path]);
        bad.definitions[0].removed_at = proof.map(str::to_owned);
        rejected(&mut person, m.sharing(bad));
    }
    let mut chosen = selection(&tip, &[STYLE]);
    chosen.definitions[0].removed_at = Some(at.into());
    let (_control, offer, remote) = m.share(chosen);
    let query = review_file(&remote, &offer, STYLE);
    let (mut peer, review) = m.preview(&query);
    assert!(review.incoming.is_none());
    assert!(
        !serde_json::to_string(&review)
            .unwrap()
            .contains("Only the old owner text")
    );
    assert_eq!(review.local_text.as_deref(), Some("Only the local text"));
    assert_eq!(request(&mut peer, FleetRequest::Cancel {}), FleetReply::Cancelled {});
    assert_eq!(catalog(&m.reader)["revision"], here);
    let (mut peer, review) = m.preview(&query);
    assert_eq!(apply(&mut peer, &review)["result"], "saved");
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
    let (mut peer, review) = m.preview(&query);
    assert_eq!(review.local_text, None);
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    let restored = home(&m.reader, json!({"action":"recover","path":STYLE,"revision":here}));
    assert_eq!(restored["result"], "saved");
    assert_eq!(contents(&m.reader, STYLE), "Only the local text");
    assert_eq!(catalog(&m.owner)["paths"], json!([PERSONAL]));
}

#[test]
fn editing_the_source_closing_a_route_or_revoking_either_pairing_ends_an_unconfirmed_review() {
    let m = Machines::new();
    let first = save(&m.owner, STYLE, "First", None);
    let (mut control, offer, remote) = m.share(selection(&first, &[STYLE]));
    let (mut peer, review) = m.preview(&review_file(&remote, &offer, STYLE));
    let second = save(&m.owner, STYLE, "Second", Some(&first));
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert!(read(&mut control).is_err());
    let (control, offer, remote) = m.share(selection(&second, &[STYLE]));
    let (mut peer, review) = m.preview(&review_file(&remote, &offer, STYLE));
    drop(control);
    wait_until("the home route closes", || TcpStream::connect(remote.address).is_err());
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    let (mut control, newer, remote) = m.share(selection(&second, &[STYLE]));
    assert_ne!(offer.route, newer.route);
    rejected(
        &mut peer,
        FleetRequest::ReviewHome(Box::new(review_file(&remote, &offer, STYLE))),
    );
    let query = review_file(&remote, &newer, STYLE);
    let (mut peer, review) = m.preview(&query);
    revoke(&m.owner, &m.pair);
    assert!(read(&mut control).is_err());
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    revoke(&m.reader, &m.pair.reversed());
    let pair = pair_machines(&m.owner, &m.reader);
    assert_ne!(pair.pairing, m.pair.pairing);
    rejected(&mut peer, FleetRequest::ReviewHome(Box::new(query)));
    let m = Machines { pair, ..m };
    let (_control, offer, remote) = m.share(selection(&second, &[STYLE]));
    let (mut peer, review) = m.preview(&review_file(&remote, &offer, STYLE));
    revoke(&m.reader, &m.pair.reversed());
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
}

#[test]
fn home_and_thread_routes_keep_separate_permissions_until_the_pairing_is_removed() {
    let m = Machines::new();
    let revision = save(&m.owner, STYLE, "Short sentences.", None);
    let (mut files, offer, remote) = m.share(selection(&revision, &[STYLE]));
    let (mut sharing, threads) = threads::share(&m.owner, &m.pair, true);
    let refresh = |destination| {
        threads::ask(
            &m.reader,
            PairedThreadsRequest::Refresh {
                destination,
                after: None,
            },
        )
    };
    assert_eq!(report(&m.reader, &threads, inspect()), FleetReport::VerificationOnly {});
    assert!(refresh(remote.clone()).is_err());
    let (mut peer, review) = m.preview(&review_file(&remote, &offer, STYLE));
    assert!(
        matches!(refresh(threads.clone()), Ok(PairedThreadsReply::Refreshed { destination, .. }) if destination == threads)
    );
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
    revoke(&m.owner, &m.pair);
    assert!(read(&mut files).is_err());
    assert!(read(&mut sharing).is_err());
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
}

#[test]
fn linking_carries_nothing_and_only_a_current_link_can_receive_its_project_definitions() {
    let m = Machines::new();
    let there = projects::project(&m.owner, &m.a.0.join("Manuscript"), None);
    let here = projects::project(&m.reader, &m.b.0.join("Drafts"), None);
    let other = projects::project(&m.reader, &m.b.0.join("Other"), None);
    let source = format!("project/{there}/instructions/style.md");
    let target = format!("project/{here}/instructions/style.md");
    let revision = save(&m.owner, &source, "Short sentences.", None);
    unrelated_thread(&m.owner, "t-own");
    let (_project, project) = projects::share(&m.owner, &m.pair, &there);
    let (place, _) = projects::inspect(&m.reader, &project);
    let link = projects::link(&m.reader, &here, &project, &place);
    assert_eq!(report(&m.reader, &project, inspect()), FleetReport::VerificationOnly {});
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
    let before = call(&mut handshake(&m.reader.person), json!({"op":"list-projects"}));
    let (_control, offer, remote) = m.share(selection(&revision, &[&source]));
    let wrong = LinkedProjectRequest::Inspect {
        destination: remote.clone(),
    };
    assert!(
        projects::ask(&m.reader, wrong)
            .unwrap_err()
            .contains("does not share a project")
    );
    let targets = LinkedProjectRequest::GoalTask {
        operation: Box::new(LinkedGoalTask::Targets {
            link: Box::new(link.clone()),
            address: remote.address,
        }),
    };
    assert!(
        projects::ask(&m.reader, targets)
            .unwrap_err()
            .contains("assignment route")
    );
    let mut query = review_file(&remote, &offer, &source);
    let mut person = handshake(&m.reader.person);
    rejected(&mut person, FleetRequest::ReviewHome(Box::new(query.clone())));
    let mut forged = link.clone();
    forged.local = other.clone();
    query.link = Some(forged);
    rejected(&mut person, FleetRequest::ReviewHome(Box::new(query.clone())));
    query.link = Some(link.clone());
    let (mut peer, review) = m.preview(&query);
    assert_eq!(review.request.target().unwrap().to_string(), target);
    projects::ask(&m.reader, LinkedProjectRequest::Unlink { link }).unwrap();
    assert_eq!(apply(&mut peer, &review)["reply"], "error");
    assert_eq!(catalog(&m.reader)["paths"], json!([]));
    query.link = Some(projects::link(&m.reader, &here, &project, &place));
    let (mut peer, review) = m.preview(&query);
    assert_eq!(apply(&mut peer, &review)["result"], "saved");
    assert_eq!(catalog(&m.reader)["paths"], json!([target]));
    let unrelated = home(&m.reader, json!({"action":"resolve","context":{"project":other}}));
    assert_eq!(unrelated["definitions"], json!([]));
    let mut person = handshake(&m.reader.person);
    assert_eq!(call(&mut person, json!({"op":"list-projects"})), before);
    assert_eq!(call(&mut person, json!({"op":"list"}))["threads"], json!([]));
}

#[test]
fn a_private_selection_is_refused_as_a_whole_without_echoing_its_contents() {
    let m = Machines::new();
    let mut peer = handshake(&m.owner.person);
    save(&m.owner, PERSONAL, "Public selection.", None);
    let mut latest = None;
    for text in [
        "Use token=example-private.",
        "env: { API_KEY: $API_KEY//example-private\n}",
        r#"Auth type: "Bearer" example-private"#,
        r#"{"auth": {"type": "bearer", "token": "example-private"}}"#,
        r#"auth: {type: "bearer", token: "$TOKEN-example-private"}"#,
        "Client(\n  apiKey: \"example-private\", // set in the environment\n  timeout: 30,\n)",
        "Client.new(\n  api_key: \"$API_KEY\",\n  # seconds\n  password: \"example-private\"\n)",
        r#"Client.new(api_key: "$API_KEY", **options-example-private)"#,
        r#"request(params: { api_key: "example-private" }, **options)"#,
        "run(\"tool\", \"--token\", \"example-private\",\n  1)  # retry once",
        "Call helper(\nPASSWORD=\"$TOKEN\",mode=example-private\n  1)  # retry once",
        r#"PGAPPNAME="curl" psql -d 'password=$TOKEN&mode=example-private'"#,
        r#"APP="ssh" export "PASSWORD=$TOKEN example-private""#,
        r#"run("tool", "--password", "$TOKEN" + "example-private")"#,
        "Call helper(\nexport PASSWORD=\"$TOKEN\",example-private\n\n1) Next step.",
        "Call helper(\nPASSWORD=\"$TOKEN\",mode=example-private\n1) Next step.",
        "Call helper(\nPASSWORD=\"$TOKEN\",#example-private\nmode=read\n1) Next step.",
        "psql -U http -d 'password=$TOKEN&mode=example-private'",
        "deploy() {\n  PASSWORD=\"$TOKEN\",\"example-private\"\n}",
        "Use `$(`.\n\npassword: ${TOKEN})example-private",
        r#"curl -d '{"token": "$TOKEN" example-private}'"#,
        r#"login(token="$TOKEN")example-private"#,
        "grep '$(' file\ntool --password \"$TOKEN\")example-private",
        r#"export "PASSWORD='$TOKEN' example-private""#,
        "sed 's/[\"]//g'\ntool '--password' \"$TOKEN\",\"example-private\"",
        r#"printf '{"result":'
tool --password "$TOKEN","example-private"
printf '}'"#,
        r#"export "PASSWORD=$(gh auth token)&mode=example-private""#,
        r#"tool '--password' "$TOKEN","example-private""#,
        "export PASSWORD=${TOKEN}}",
        "export PASSWORD=$(gh auth token)]",
        r#"{"password":"$TOKEN"}!example-private"#,
        r#"Run: "PASSWORD=$TOKEN",mode=example-private"#,
        "export PASSWORD=$TOKEN[!example-private]",
        "PASSWORD=$TOKEN,.example-private",
        "Password: $(gh auth token),example-private",
        "TOKEN: ${{ secrets.KEY }}]example-private",
        r#"curl -H "Authorization: Bearer $TOKEN&mode=example-private""#,
        r#"export "PASSWORD=$TOKEN"!"#,
        r#"{"password":"$ummer2026!"}"#,
        r#"export PASSWORD="$(gh auth token)"!"#,
        r#"export PASSWORD="$(gh auth token)"'! example-private'"#,
        "postgres://${DB_USER}:example-private@db.example.org/app",
        "https://<user>:example-private@example.org",
        "export PASSWORD='#example-private'",
        r##"{"password":"#example-private"}"##,
        "PASSWORD='&example-private'",
        "PASSWORD=';example-private'",
        "PASSWORD=#example-private",
        "Password:\n```\nexample-private\n```",
        "> Password:\n> example-private",
        "Set serviceApiKey = example-private",
        "**Password:** example-private",
        "Run tool --password example-private",
        "curl -u person:example-private https://example.org/",
        "curl --user=person:example-private https://example.org/",
        "Use Basic YTpi for example-private",
        "Use Basic YTpi.",
        "Set `Basic YTpi` for this request.",
        "Set **Basic** *YTpi*.",
        "alias deploy='TOKEN=example-private ./deploy'",
        "https://example.org/#access_token=example-private",
        "https://person:example-private@example.org/",
        "https://example.org/search?q=1&token=example-private",
        "-----BEGIN EXAMPLE PRIVATE KEY-----",
        "Hidden \u{202e}example-private",
        "<shared-clipboard>example-private</shared-clipboard>",
    ] {
        let revision = save(&m.owner, STYLE, text, latest.as_deref());
        write(&mut peer, m.sharing(selection(&revision, &[PERSONAL, STYLE])));
        let message = read(&mut peer).unwrap_err();
        assert!(!message.contains("example-private") && !message.contains("ummer2026"));
        latest = Some(revision);
    }
    let secret_name = "global/instructions/sk-example-private.md";
    let revision = save(&m.owner, secret_name, "Public text.", None);
    write(&mut peer, m.sharing(selection(&revision, &[secret_name])));
    let refusal = read(&mut peer).unwrap_err();
    assert!(!refusal.contains("example-private"));
    let (_control, offer, remote) = m.share(selection(&revision, &[PERSONAL]));
    let mut forged = review_file(&remote, &offer, PERSONAL);
    forged.file.offer.selection = selection(&revision, &[PERSONAL, secret_name]);
    let mut reader = handshake(&m.reader.person);
    write(&mut reader, FleetRequest::ReviewHome(Box::new(forged)));
    let refusal = read(&mut reader).unwrap_err();
    assert!(refusal.contains("Keep private values") && !refusal.contains("example-private"));
    let (mut session, review) = m.preview(&review_file(&remote, &offer, PERSONAL));
    assert_eq!(apply(&mut session, &review)["result"], "saved");
    assert_eq!(catalog(&m.reader)["paths"], json!([PERSONAL]));
    for machine in [&m.owner, &m.reader] {
        assert!(!machine.log_text().contains("example-private"));
    }
}

#[test]
fn a_private_definition_is_identified_by_its_public_path_without_echoing_the_text() {
    let m = Machines::new();
    save(&m.owner, PERSONAL, "Public selection.", None);
    let revision = save(&m.owner, STYLE, "Use token=example-private.", None);
    let mut person = handshake(&m.owner.person);
    write(&mut person, m.sharing(selection(&revision, &[PERSONAL, STYLE])));
    let refusal = read(&mut person).unwrap_err();
    assert!(refusal.contains(STYLE), "{refusal}");
    assert!(!refusal.contains("example-private") && !refusal.contains(PERSONAL));
}

#[test]
fn routine_skill_examples_switches_and_long_public_ids_can_be_offered_and_read() {
    let m = Machines::new();
    let mut examples = Vec::new();
    for (name, body) in [
        (
            "github",
            include_str!("../../../../../base/desktop/skills/crowbaros/github.md"),
        ),
        (
            "software",
            "Pass a secret to a program with `op run` alone, as in\n`KEY=op://vault/item/field op run -- program`.",
        ),
        (
            "requests",
            r#"Run `curl --header "Authorization: Bearer $(gh auth token)" https://example.org`."#,
        ),
        (
            "commands",
            r#"bash -c 'GH_TOKEN=$GITHUB_TOKEN gh pr list'
{"args":["curl","-H","Authorization: Bearer $TOKEN","https://example.org"]}
curl --header "Content-Type: application/json" https://example.org"#,
        ),
    ] {
        examples.push((
            format!("global/skills/{name}/SKILL.md"),
            format!("---\nname: {name}\ndescription: Reference.\n---\n{body}"),
        ));
    }
    examples.push(("machine/agent1234567890123456789012345678900/instructions/style.md".into(),
        "Headers: use level-2 headings.\nSecrets: keep them in the password manager.\nShortcut keys: Ctrl+K\nSee commit 0123456789abcdef0123456789abcdef01234567 at ssh://git@example.org/org/repo.git".into()));
    for (path, text) in &examples {
        save(&m.owner, path, text, None);
    }
    let project = "project/guide/project.json";
    let preferences = json!({
        "name":"Guide", "icon":"pencil", "pinned":false,
        "switches":{"fast_pass":true,"show_headers":false},
        "actions":[{"id":"check","name":"Check","command":"tool --token-limit 10"}]
    });
    let preferences = crowbar_protocol::lever::ProjectPreferences::read(&preferences.to_string()).unwrap();
    save(
        &m.owner,
        project,
        &serde_json::to_string_pretty(&preferences).unwrap(),
        None,
    );
    let compact = "project/compact/project.json";
    let revision = save(&m.owner, compact, &serde_json::to_string(&preferences).unwrap(), None);
    let mut paths: Vec<_> = examples.iter().map(|(path, _)| path.as_str()).collect();
    paths.extend([project, compact]);
    let (_control, offer, remote) = m.share(selection(&revision, &paths));
    for (path, text) in &examples {
        let (mut peer, review) = m.preview(&review_file(&remote, &offer, path));
        assert_eq!(review.incoming.as_ref(), Some(text));
        assert_eq!(request(&mut peer, FleetRequest::Cancel {}), FleetReply::Cancelled {});
    }
}

#[test]
fn a_shared_role_and_team_are_reviewed_separately_and_leave_local_instructions_alone() {
    let m = Machines::new();
    let role = "global/roles/style.md";
    let team = "global/teams/style.json";
    let instructions = "Check the references.";
    let members = r#"{"members":[{"role":"style"}]}"#;
    save(&m.reader, STYLE, "Local wording.", None);
    save(&m.owner, role, instructions, None);
    let revision = save(&m.owner, team, members, None);
    let (_control, offer, remote) = m.share(selection(&revision, &[role, team]));
    let (mut person, preview) = m.preview(&review_file(&remote, &offer, role));
    assert_eq!(preview.incoming.as_deref(), Some(instructions));
    assert_eq!(catalog(&m.reader)["paths"], json!([STYLE]));
    assert_eq!(apply(&mut person, &preview)["result"], "saved");
    assert_eq!(catalog(&m.reader)["paths"], json!([STYLE, role]));
    let (mut person, preview) = m.preview(&review_file(&remote, &offer, team));
    assert_eq!(preview.incoming.as_deref(), Some(members));
    assert_eq!(apply(&mut person, &preview)["result"], "saved");
    assert_eq!(contents(&m.reader, role), instructions);
    assert_eq!(contents(&m.reader, team), members);
    assert_eq!(contents(&m.reader, STYLE), "Local wording.");
}
