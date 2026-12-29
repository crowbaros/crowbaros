// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, VERSION_1, read_frame, state_version, write_frame};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Mutex, mpsc},
    thread,
};

pub(crate) const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGP4DwABAQEAsTj2FAAAAABJRU5ErkJggg==";

fn turn() -> Value {
    json!({
        "turn":1,"state":"working","message":"Inspect","answer":"A","started":1_800_000_000,
        "requests":[{"request":"done","act":"a","state":"answered","answer":"once"}],
        "changes":{"files":diffs::FILES.len(),"incomplete":true,"with_others":1},
        "images":[{"id":"img-a","mime_type":"image/png","width":1,"height":1,"label":"Desk"}],
        "documents":[{"id":"doc-a","name":"notes.txt","mime_type":"text/plain","size":5,"path":"/private/doc-a.txt"}],
        "steered":[{"text":"And this","at":1,"order":9,"documents":[
            {"id":"doc-b","name":"more.txt","mime_type":"text/plain","size":6,"path":"/private/doc-b.txt"}]}],
        "acts":[{"act":"a","title":"Draw","detail":"Start","generated_image":{
            "id":"image-b","mime_type":"image/png","width":1,"height":1,
            "source":{"harness":"demo"},"model":"m","thumbnail_base64":PNG
        }}],
        "subagents":[{"subagent":"sub","title":"Check"}]
    })
}

pub(crate) struct Person {
    writer: Arc<Mutex<UnixStream>>,
    actions: mpsc::Receiver<Value>,
    turn: Arc<Mutex<Value>>,
}

impl Person {
    pub(crate) fn accept(listener: &UnixListener, title: &'static str) -> Self {
        let home = listener
            .local_addr()
            .unwrap()
            .as_pathname()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        let mut reader = connect(listener);
        let writer = Arc::new(Mutex::new(reader.try_clone().unwrap()));
        let (tx, actions) = mpsc::channel();
        let output = Arc::clone(&writer);
        let turn = Arc::new(Mutex::new(turn()));
        let current = Arc::clone(&turn);
        thread::spawn(move || {
            let mut waits = vec![json!({"wait":"w","thread":"t","on":"time","what":"At 9:00","next":1_800_000_000})];
            while let Ok(request) = read_frame::<Value>(&mut reader, DEFAULT_MAX_FRAME) {
                let op = request["op"].as_str().unwrap();
                let reply = match op {
                    "projects" => {
                        assert_eq!(request["watch"], true);
                        json!({"reply":"projects","home":home,
                            "projects":[{"id":"p","name":"Project","primary":"/project"}],
                            "hidden":[{"id":"gone","name":"Old","primary":"/old","icon":"pencil","pinned":true,"archive":"a1"},
                                      {"id":"removed","name":"Removed","primary":"/removed"}]})
                    }
                    "list" => {
                        assert_eq!(request["watch"], true);
                        assert_eq!(request["archived"], true);
                        json!({"reply":"list","threads":[
                            {"thread":"t","project":"p","cwd":"/project","working":true,"waiting":true,"title":title,"unread":true},
                            {"thread":"old","archived":true}
                        ]})
                    }
                    "remote-status" => json!({"reply":"remote-status","roots":["t"],"shares":["t"],"prompts":{
                        "t":[{"request":"allow","answers":[{"answer":"once"}]},
                             {"request":"private","secret":{"reason":"Sign in","fields":[{"name":"code","label":"Code"}],"ttl_seconds":300,"expires_at":2000000000}}]
                    }}),
                    "waits" => {
                        assert_eq!(request["watch"], true);
                        json!({"reply":"waits","waits":waits})
                    }
                    "tasks" => {
                        json!({"reply":"tasks","thread":request["thread"],"tasks":[super::delegation::task("working")]})
                    }
                    "resume" if request["thread"] == "t" => {
                        json!({"reply":"resumed","thread":"t","working":true,"turns":[*current.lock().unwrap()]})
                    }
                    "resume" => json!({"reply":"resumed","thread":request["thread"],"turns":[]}),
                    "read-turns" => json!({"reply":"turns","thread":"t","turns":[*current.lock().unwrap()]}),
                    "read-text" => {
                        assert_eq!(request["text"], "act");
                        assert_eq!(request["act"], "a");
                        json!({"reply":"text","thread":"t","turn":1,"text":"act","act":"a","offset":5,"slice":"é","bytes":8})
                    }
                    "read-changes" => diffs::changes(&request),
                    "read-attachment" => {
                        assert_eq!(request["id"], "img-a");
                        json!({"reply":"attachment","id":"img-a","mime_type":"image/png","width":1,"height":1,"data_base64":PNG})
                    }
                    "commands" => json!({"reply":"commands","thread":request["thread"],"instance":"h","commands":[
                        {"name":"review","description":"Review the changes"},{"kind":"skill","name":"notes"},{"name":"stop"}
                    ]}),
                    _ => {
                        tx.send(request.clone()).unwrap();
                        match op {
                            "send" if request["text"] == "lose reply" => {
                                reader.shutdown(std::net::Shutdown::Both).unwrap();
                                return;
                            }
                            "send" if request["retry"].is_object() => history::reply(&request),
                            "fork-thread" | "finish-thread" => history::reply(&request),
                            "send" if request["thread"] == "t" => {
                                json!({"reply":"queued","thread":"t","turn":1,"queued":"q","state":"steering"})
                            }
                            "send" => json!({"reply":"sent","thread":"new","turn":1}),
                            "archive-project" => {
                                json!({"reply":"closing","thread":"t","revision":"w","end":"archive","project":request["project"],"request":request["request"]})
                            }
                            "restore-project" => json!({"reply":"project-archived","project":request["project"]}),
                            "archive" if request["thread"] == "w" => {
                                json!({"reply":"closing","thread":"w","revision":"w","end":"archive"})
                            }
                            "archive" => json!({"reply":"archived","thread":"t","archived":true}),
                            "set-model" => json!({"reply":"model-set","thread":"t","instance":"h","model":"m"}),
                            "set-effort" => json!({"reply":"effort-set","thread":"t","effort":"high"}),
                            "set-mode" => json!({"reply":"mode-set","thread":"t","mode":"ask"}),
                            "set-switch" => {
                                let switches = json!({request["switch"].as_str().unwrap(): request["on"]});
                                let change = json!({"event":"thread-updated","thread":"t","switches":switches});
                                write_frame(&mut *output.lock().unwrap(), &change).unwrap();
                                json!({"reply":"switches-set","thread":"t","switches":switches})
                            }
                            "seen" | "mark-unread" => {
                                let change = json!({"event":"thread-updated","thread":"t","unread":op=="mark-unread"});
                                write_frame(&mut *output.lock().unwrap(), &change).unwrap();
                                json!({"reply":"ok"})
                            }
                            "end-wait" => {
                                for wait in waits.drain(..) {
                                    let ended = json!({"event":"wait","state":"ended","wait":wait,"why":"ended"});
                                    write_frame(&mut *output.lock().unwrap(), &ended).unwrap();
                                }
                                json!({"reply":"ok"})
                            }
                            _ => json!({"reply":"ok"}),
                        }
                    }
                };
                if write_frame(&mut *output.lock().unwrap(), &reply).is_err() {
                    break;
                }
            }
        });
        Self { writer, actions, turn }
    }

    pub(super) fn set_turn(&self, turn: Value) {
        *self.turn.lock().unwrap() = turn;
    }

    pub(super) fn event(&self, event: Value) {
        write_frame(&mut *self.writer.lock().unwrap(), &event).unwrap();
    }

    pub(super) fn action(&self, op: &str) -> Value {
        let action = self.actions.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(action["op"], op);
        action
    }

    pub(super) fn quiet(&self) {
        assert!(self.actions.try_recv().is_err());
    }
}

pub(super) fn connect(listener: &UnixListener) -> UnixStream {
    let mut ready = [PollFd::new(listener, PollFlags::IN)];
    let timeout = Timespec::try_from(TIMEOUT).unwrap();
    assert_eq!(poll(&mut ready, Some(&timeout)).unwrap(), 1);
    let (mut reader, _) = listener.accept().unwrap();
    greet(&mut reader);
    reader
}

pub(super) fn greet(reader: &mut UnixStream) {
    reader.set_read_timeout(Some(TIMEOUT)).unwrap();
    state_version(reader, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
}

pub(super) fn hold_models(listener: &UnixListener) -> UnixStream {
    let mut peer = connect(listener);
    assert_eq!(
        read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["op"],
        "status"
    );
    write_frame(
        &mut peer,
        &json!({"reply":"status","version":"1","harnesses":[{"id":"h","name":"Demo"}]}),
    )
    .unwrap();
    let models = read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(models["op"], "models");
    assert_eq!(models["cwd"], "/project");
    peer
}

pub(super) fn finish_models(mut peer: UnixStream) {
    write_frame(
        &mut peer,
        &json!({"reply":"models","instance":"h","models":[{"id":"m"}],"modes":[{"id":"ask"}]}),
    )
    .unwrap();
    assert_eq!(
        read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["op"],
        "efforts"
    );
    write_frame(
        &mut peer,
        &json!({"reply":"efforts","instance":"h","model":"m","efforts":[{"id":"high"}]}),
    )
    .unwrap();
}
