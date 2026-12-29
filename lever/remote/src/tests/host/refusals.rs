// SPDX-License-Identifier: MIT

use super::*;
use base64::engine::general_purpose::STANDARD;
use crowbar_ipc::frames::{LARGE_MAX_FRAME, read_frame, write_frame};
use crowbar_protocol::remote::lever::{
    CopyStart, MessagePart, Place, ReadDiff, Request, SecretAnswer, Target, TextSource, TurnId, UploadKind,
};
use std::{
    collections::BTreeMap,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    thread,
};

const KEY: &str = "0123456789abcdef0123456789abcdef";

macro_rules! requests {
    ($($kind:ident { $($asked:expr => $fields:tt),+ $(,)? })+) => {
        fn requests() -> Vec<(Option<&'static str>, Request)> {
            fn listed(request: &Request) {
                match request {
                    $(Request::$kind { .. } => {})+
                }
            }
            let requests = vec![$($(($asked, Request::$kind $fields)),+),+];
            requests.iter().for_each(|(_, request)| listed(request));
            requests
        }
    };
}

fn new(project: Option<&str>, place: Option<Place>) -> Target {
    Target::New {
        project: project.map(Into::into),
        instance: "h".into(),
        model: "m".into(),
        effort: None,
        mode: "ask".into(),
        place,
        switches: None,
    }
}

fn copy() -> Place {
    Place::Copy {
        id: "c".into(),
        key: KEY.into(),
    }
}

fn thread() -> Target {
    Target::Thread { thread: "t".into() }
}

requests! {
    Projects { None => {} }
    Threads { None => { archived: false } }
    Turns {
        Some("resume") => { thread: "t".into(), before: None },
        Some("read-turns") => { thread: "t".into(), before: Some(TurnId(2)) },
    }
    Choices { Some("status") => { project: Some("p".into()), thread: None } }
    ReadText { Some("read-text") => { thread: "t".into(), turn: TurnId(1), source: TextSource::Answer {}, offset: 0 } }
    TurnChanges { Some("read-changes") => { thread: "t".into(), turn: TurnId(1) } }
    ReadDiff {
        Some("read-changes") => {
            0: ReadDiff { thread: "t".into(), turn: TurnId(1), file: 0, path: "a".into(), offset: 0 }
        }
    }
    ReadImage { Some("read-turns") => { thread: "t".into(), image: "1:sent:a".into() } }
    Send {
        Some("send") => { target: thread(), text: "Go".into(), quotes: vec![], uploads: vec![] },
        Some("send") => { target: thread(), text: "Go".into(), quotes: vec![], uploads: vec!["UPLOAD".into()] },
        Some("send") => { target: new(None, None), text: "Go".into(), quotes: vec![], uploads: vec![] },
        Some("send") => { target: new(Some("p"), None), text: "Go".into(), quotes: vec![], uploads: vec![] },
        Some("send") => {
            target: new(Some("p"), Some(Place::Folder {})), text: "Go".into(), quotes: vec![], uploads: vec![]
        },
        Some("launch-thread") => {
            target: new(Some("p"), Some(copy())), text: "Go".into(), quotes: vec![], uploads: vec![]
        },
    }
    BeginUpload { None => { kind: UploadKind::Document, name: "a".into(), bytes: 0 } }
    AppendUpload { None => { upload: "a".into(), offset: 0, data_base64: String::new() } }
    CancelUpload { None => { upload: "a".into() } }
    Stop { Some("stop") => { thread: "t".into(), turn: TurnId(1) } }
    Answer {
        Some("answer") => {
            thread: "t".into(), prompt: "allow".into(), answer: "once".into(), responses: BTreeMap::new()
        }
    }
    AnswerSecret {
        Some("answer-secret") => { thread: "t".into(), prompt: "private".into(), answer: SecretAnswer::Decline {} }
    }
    Seen { Some("seen") => { thread: "t".into() } }
    MarkUnread { Some("mark-unread") => { thread: "t".into() } }
    SetModel { Some("set-model") => { thread: "t".into(), instance: "h".into(), model: "m".into() } }
    SetEffort { Some("set-effort") => { thread: "t".into(), effort: None } }
    SetMode { Some("set-mode") => { thread: "t".into(), mode: "ask".into() } }
    SetSwitch { Some("set-switch") => { thread: "t".into(), switch: "fast".into(), on: true } }
    Rename { Some("rename") => { thread: "t".into(), title: "New".into() } }
    Archive { Some("archive") => { thread: "t".into(), archived: true } }
    Commands { Some("commands") => { thread: Some("t".into()), instance: None } }
    Unqueue { Some("unqueue") => { thread: "t".into(), queued: "q".into() } }
    StopCommand { Some("stop-command") => { thread: "t".into(), work: "a".into() } }
    WithdrawTask { Some("withdraw-task") => { thread: "t".into(), task: "a".into() } }
    StopGroup { Some("stop-group") => { thread: "t".into(), group: "a".into() } }
    Search { Some("search-history") => { text: "a".into(), project: None, cursor: None } }
    Delete { Some("delete") => { thread: "t".into() } }
    RegenerateTitle { Some("regenerate-title") => { thread: "t".into() } }
    Finish { Some("finish-thread") => { thread: "t".into(), turns: 1, finished: true } }
    Fork {
        Some("fork-thread") => {
            thread: "t".into(), key: KEY.into(), turn: TurnId(1), part: MessagePart::Reply {}, before: false
        }
    }
    Retry { Some("send") => { thread: "t".into(), turn: TurnId(1), repeat: false } }
    Waits { Some("waits") => {} }
    EndWait { Some("end-wait") => { thread: "t".into(), wait: "w".into() } }
    Tasks { Some("tasks") => { thread: "t".into(), before: None } }
    DelegateTargets { Some("delegate-targets") => { thread: "t".into() } }
    TaskEvidence { Some("task-evidence") => { thread: "t".into() } }
    ProjectStart { Some("check-work-folder") => { project: "p".into() } }
    ProjectCopies { Some("project-copies") => { project: "p".into(), before: None } }
    ProjectActions { Some("list-projects") => { project: "p".into() } }
    ProjectNotes { Some("project-notes") => { project: "p".into(), search: None, before: None } }
    PreviewProjectArchive { Some("preview-project-archive") => { project: "p".into() } }
    ListFolders { Some("list-dirs") => { path: "work".into() } }
    OpenProject {
        Some("open-project") => { path: "work".into(), project: None },
        Some("add-project-folder") => { path: "work".into(), project: Some("p".into()) },
    }
    CreateProject { Some("open-project") => { parent: "work".into(), name: "garden".into() } }
    MakeProject { Some("make-project") => { thread: "t".into(), name: "garden".into() } }
    UpdateProject {
        Some("update-project") => { project: "p".into(), name: Some("New".into()), pinned: None, icon: None }
    }
    ArchiveProject { Some("archive-project") => { project: "p".into(), revision: "r".into() } }
    RestoreProject { Some("restore-project") => { project: "gone".into() } }
    RemoveProject { Some("remove-project") => { project: "p".into() } }
    PrepareCopy {
        Some("create-project-copy") => { project: "p".into(), key: KEY.into(), start: CopyStart::Current {} }
    }
    CancelCopy { Some("cancel-project-copy") => { project: "p".into(), key: KEY.into() } }
    RunAction {
        Some("run-project-script") => { project: "p".into(), action: "a".into(), revision: "r".into(), copy: None },
        Some("project-copies") => {
            project: "p".into(), action: "a".into(), revision: "r".into(), copy: Some("c".into())
        },
    }
    StopAction { Some("cancel-project-script") => { run: "r".into() } }
}

#[derive(Default)]
struct Refusing {
    asked: Option<&'static str>,
    message: String,
    refused: Vec<String>,
}

fn usual(op: &str, home: &Path) -> Option<Value> {
    Some(match op {
        "projects" => json!({"reply":"projects","home":home,"projects":[{"id":"p","name":"P","primary":"/project"}],
            "hidden":[{"id":"gone","name":"Old","primary":"/old","archive":"a1"}]}),
        "list" => json!({"reply":"list","threads":[{"thread":"t","project":"p","cwd":"/project"}]}),
        "waits" => json!({"reply":"waits","waits":[{"wait":"w","thread":"t","on":"time","what":"At 9:00"}]}),
        "remote-status" => json!({"reply":"remote-status","roots":[],"shares":[],"prompts":{
            "t":[{"request":"allow","answers":[{"answer":"once"}]},
                 {"request":"private","secret":{"reason":"Sign in","fields":[{"name":"code","label":"Code"}],
                    "ttl_seconds":300,"expires_at":2_000_000_000}}]}}),
        _ => return None,
    })
}

fn refuse(mut peer: UnixStream, home: &Path, refusing: &Mutex<Refusing>) {
    peer.set_read_timeout(None).unwrap();
    while let Ok(request) = read_frame::<Value>(&mut peer, LARGE_MAX_FRAME) {
        let op = request["op"].as_str().unwrap();
        let mut refusing = refusing.lock().unwrap();
        let reply = usual(op, home).filter(|_| refusing.asked != Some(op)).unwrap_or_else(|| {
            refusing.refused.push(op.to_owned());
            json!({"reply":"error","code":"refused","message":refusing.message,"request":request["request"].as_str()})
        });
        drop(refusing);
        if write_frame(&mut peer, &reply).is_err() {
            break;
        }
    }
}

fn upload(phone: &Phone) -> String {
    let begun = phone.lever(json!({"type":"begin_upload","kind":"document","name":"a","bytes":1}));
    let id = begun["upload"].as_str().unwrap();
    phone.lever(json!({"type":"append_upload","upload":id,"offset":0,"data_base64":STANDARD.encode("a")}));
    id.to_owned()
}

#[test]
fn no_refusal_of_any_request_names_a_path_from_the_root() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().to_owned();
    fs::create_dir(home.join("work")).unwrap();
    let path = home.join("person");
    let listener = UnixListener::bind(&path).unwrap();
    let refusing = Arc::new(Mutex::new(Refusing::default()));
    let (shared, place) = (Arc::clone(&refusing), home.clone());
    thread::spawn(move || {
        while let Ok((mut peer, _)) = listener.accept() {
            let (refusing, home) = (Arc::clone(&shared), place.clone());
            thread::spawn(move || {
                person::greet(&mut peer);
                refuse(peer, &home, &refusing);
            });
        }
    });
    let (_server, address, [grant]) = serve(&dir, path, [Scopes::PAIRING]);
    let phone = Phone::pair(address, grant);
    phone.subscribe(None).snapshot();
    let own = home.join("work/my stuff");
    let mut leaks = Vec::new();
    for (asked, request) in requests() {
        for (folder, named) in [
            ("/private/client files", None),
            ("/fast", None),
            (own.to_str().unwrap(), Some("~/work/my stuff")),
        ] {
            let message = format!("Could not find {folder}. Check its location.");
            *refusing.lock().unwrap() = Refusing {
                asked,
                message,
                refused: Vec::new(),
            };
            let mut request = serde_json::to_value(&request).unwrap();
            if request["uploads"] == json!(["UPLOAD"]) {
                request["uploads"] = json!([upload(&phone)]);
            }
            let reply = phone.lever(request.clone());
            let refused = std::mem::take(&mut refusing.lock().unwrap().refused);
            match asked {
                Some(asked) => {
                    assert!(refused.iter().any(|op| op == asked), "{request}: {refused:?}");
                    assert_eq!(reply["type"], "error", "{request}");
                }
                None => assert!(refused.is_empty(), "{request}: {refused:?}"),
            }
            let shown = reply["message"].as_str().unwrap_or_default();
            let kept = named.map(|named| format!("Could not find {named}. Check its location."));
            if shown.contains('/') && kept.as_deref() != Some(shown) {
                leaks.push(format!("{}: {shown}", request["type"]));
            }
        }
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}
