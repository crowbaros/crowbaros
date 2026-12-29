// SPDX-License-Identifier: MIT

use super::*;
use wire::State;

const PHONE: &str = "0123456789abcdef0123456789abcdef";
const DESKTOP: &str = "fedcba9876543210fedcba9876543210";

fn git(folder: &Path, args: &[&str]) {
    let status = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.org"])
        .args(args)
        .current_dir(folder)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn negotiated(turns: usize) -> RealLever {
    let step = json!({"steps":[{"kind":"text","text":"All done."}]});
    let real =
        RealLever::start(|_| json!({"modes":true,"models":[{"id":"m","name":"Model"}],"turns":vec![step; turns]}));
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["projects"]});
    assert_eq!(real.phone.negotiate(offer)["features"], json!(["projects"]));
    real
}

fn open(real: &RealLever, path: &str) -> String {
    let saved = real
        .phone
        .lever(json!({"type":"open_project","path":path,"project":null}));
    assert_eq!(saved["type"], "project_saved", "{saved}");
    saved["project"].as_str().unwrap().to_owned()
}

fn ready(real: &RealLever, request: &Value, kind: &str) -> Value {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let reply = real.phone.lever(request.clone());
        if reply["type"] == kind {
            return reply;
        }
        assert_eq!(reply["type"], "preparing", "{reply}");
        assert!(Instant::now() < deadline, "still preparing");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_starts_a_thread_in_a_new_copy_as_the_desktop_does() {
    let real = negotiated(3);
    let work = real.dir().join("home/work");
    let book = work.join("book");
    fs::create_dir_all(&book).unwrap();
    std::os::unix::fs::symlink("/usr", work.join("out")).unwrap();
    fs::write(book.join("cover.md"), "Blue").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &["commit", "-q", "-m", "Start"],
        &["branch", "drawings"],
    ] {
        git(&book, args);
    }
    let folders = real.phone.lever(json!({"type":"list_folders","path":"work"}));
    assert_eq!(folders["folders"], json!(["book"]), "{folders}");
    let project = open(&real, "work/book");
    let start = real.phone.lever(json!({"type":"project_start","project":project}));
    assert_eq!(start["branches"]["current"], "main", "{start}");
    assert_eq!(start["branches"]["names"], json!(["drawings", "main"]));

    let prepare =
        json!({"type":"prepare_copy","project":project,"key":PHONE,"start":{"type":"branch","name":"drawings"}});
    let copy = ready(&real, &prepare, "copy")["copy"]["id"].clone();
    let mut view = real.watch();
    let choices = real
        .phone
        .lever(json!({"type":"choices","project":project,"thread":null}));
    let instance = &choices["instances"][0];
    let (model, mode) = (&instance["models"][0]["id"], &instance["modes"][0]["id"]);
    let send = json!({"type":"send","text":"Draw a cover","target":{"type":"new","project":project,
        "instance":instance["id"],"model":model,"effort":null,"mode":mode,"place":{"type":"copy","id":copy,"key":PHONE}}});
    let sent = ready(&real, &send, "sent");
    assert_eq!(ready(&real, &send, "sent"), sent);

    let mut folder = send.clone();
    folder["target"]["place"] = json!({"type":"folder"});
    let here = ready(&real, &folder, "sent")["thread"].clone();

    let mut desktop = Desktop {
        socket: connect(&real.dir().join("sockets/surface")).unwrap(),
        events: VecDeque::new(),
    };
    let made =
        desktop.ask(&json!({"op":"create-project-copy","project":project,"key":DESKTOP,"start":{"branch":"drawings"}}));
    let other = desktop.ask(&json!({"op":"send","text":"Draw a cover","project":project,"cwd":book,"draft_key":DESKTOP,
        "workspace":{"type":"existing_copy","id":made["copy"]["id"]},"instance":instance["id"],"model":model,"mode":mode}));
    let ids = [&sent["thread"], &other["thread"]].map(|id| id.as_str().unwrap().to_owned());
    for id in &ids {
        let ended = view.until(|snapshot| {
            let turn = snapshot.turns.iter().find(|turn| turn.thread == *id);
            turn.filter(|turn| turn.state != State::Running).cloned()
        });
        assert_eq!((ended.state, ended.answer.as_str()), (State::Done, "All done."));
    }
    let copies = desktop.ask(&json!({"op":"project-copies","project":project}));
    let copies = copies["copies"].as_array().unwrap();
    assert_eq!(copies.len(), 2);
    let threads = desktop.ask(&json!({"op":"list"}));
    let threads = threads["threads"].as_array().unwrap();
    let here = threads.iter().find(|thread| thread["thread"] == here).unwrap();
    assert_eq!(here["cwd"], book.to_str().unwrap());
    let started = ids.map(|id| {
        let used = copies
            .iter()
            .find(|copy| copy["used_by"]["thread"] == id.as_str())
            .unwrap();
        let folder = used["copy"]["working"]["path"].as_str().unwrap();
        assert_eq!(fs::read_to_string(Path::new(folder).join("cover.md")).unwrap(), "Blue");
        let mut thread = threads
            .iter()
            .find(|thread| thread["thread"] == id.as_str())
            .unwrap()
            .clone();
        assert_eq!(thread["cwd"], folder);
        for own in [
            "thread",
            "cwd",
            "updated",
            "started",
            "last_reply",
            "order",
            "copy_id",
            "copy_path",
            "copy_branch",
        ] {
            thread.as_object_mut().unwrap().remove(own);
        }
        let git = &used["copy"]["git"];
        (
            thread,
            used["copy"]["start"].clone(),
            git["source_branch"].clone(),
            git["base_revision"].clone(),
        )
    });
    assert_eq!(started[0], started[1]);
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_archives_restores_and_changes_a_project_for_the_phone() {
    let real = negotiated(0);
    fs::create_dir_all(real.dir().join("home/work")).unwrap();
    let mut view = real.watch();
    let made = real
        .phone
        .lever(json!({"type":"create_project","parent":"work","name":"garden"}));
    assert_eq!(made["type"], "project_saved", "{made}");
    assert!(real.dir().join("home/work/garden").is_dir());
    let project = made["project"].as_str().unwrap();
    let changed = json!({"type":"update_project","project":project,"name":"Garden","pinned":true,"icon":"pencil"});
    assert_eq!(real.phone.lever(changed)["type"], "project_saved");
    let shown = |archived: bool| {
        move |snapshot: &wire::Snapshot| {
            let details = wire::ProjectDetails {
                icon: "pencil".into(),
                pinned: true,
                archived,
            };
            let mut projects = snapshot.projects.iter();
            projects
                .find(|row| row.name == "Garden" && row.details.as_ref() == Some(&details))
                .cloned()
        }
    };
    view.until(shown(false));
    let taken = real
        .phone
        .lever(json!({"type":"create_project","parent":"work","name":"garden"}));
    assert_eq!(taken["type"], "error");
    assert!(
        !taken["message"]
            .as_str()
            .unwrap()
            .contains(real.dir().to_str().unwrap()),
        "{taken}"
    );
    let preview = real
        .phone
        .lever(json!({"type":"preview_project_archive","project":project}));
    assert_eq!(preview["scope"]["threads"], 0, "{preview}");
    let archive = |revision: &Value| {
        real.phone
            .lever(json!({"type":"archive_project","project":project,"revision":revision}))
    };
    assert_eq!(archive(&json!("stale"))["type"], "error");
    assert_eq!(archive(&preview["revision"])["type"], "ok");
    view.until(shown(true));
    assert_eq!(
        real.phone.lever(json!({"type":"restore_project","project":project}))["type"],
        "ok"
    );
    view.until(shown(false));
    assert_eq!(
        real.phone.lever(json!({"type":"remove_project","project":project}))["type"],
        "ok"
    );
    view.until(|snapshot| snapshot.projects.is_empty().then_some(()));
    assert!(real.dir().join("home/work/garden").is_dir());
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_turns_a_thread_into_a_project_for_the_phone() {
    let real = negotiated(1);
    let mut view = real.watch();
    let id = real.send("Plan a garden");
    view.until(|snapshot| {
        let mut turns = snapshot.turns.iter();
        turns
            .find(|turn| turn.thread == id && turn.state == State::Done)
            .cloned()
    });
    for name in ["../out", ".hidden", "a/b", ""] {
        let refused = real.phone.lever(json!({"type":"make_project","thread":id,"name":name}));
        assert_eq!(refused["type"], "error", "{name}");
    }
    let made = real
        .phone
        .lever(json!({"type":"make_project","thread":id,"name":"garden"}));
    assert_eq!(made["type"], "ok", "{made}");
    view.until(|snapshot| {
        let project = snapshot.projects.iter().find(|project| project.name == "garden")?;
        let thread = snapshot.threads.iter().find(|thread| thread.id == id)?;
        (thread.project.as_ref() == Some(&project.id)).then_some(())
    });
}
