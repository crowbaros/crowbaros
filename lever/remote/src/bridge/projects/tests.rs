// SPDX-License-Identifier: MIT

use super::*;
use crate::{bridge::TIMEOUT, stream::Stream};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, VERSION_1, read_frame, state_version, write_frame};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{
    os::unix::net::UnixListener,
    sync::mpsc,
    time::{Duration, Instant},
};

fn request(jobs: &Jobs, wait: Duration) -> mpsc::Receiver<Reply> {
    let (result, receive) = mpsc::channel();
    let call = Call {
        request: Request::Projects {},
        deadline: Instant::now() + wait,
        result,
        files: None,
    };
    let view = Lookup {
        home: "/home/ann".into(),
        cursor: Stream::new().unwrap().cursor(),
        runs: Vec::new(),
    };
    jobs.prepare(call, view, "p", "key", wire::CopyStart::Current {});
    receive
}

#[test]
fn a_copy_that_fails_after_its_answer_tells_the_next_request_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    let jobs = Jobs::new(&path);
    let answer = |reply: mpsc::Receiver<Reply>| reply.recv_timeout(TIMEOUT).unwrap();
    let accept = || {
        let (mut peer, _) = listener.accept().unwrap();
        state_version(&mut peer, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(
            read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["op"],
            "create-project-copy"
        );
        peer
    };
    let first = request(&jobs, Duration::from_millis(5200));
    let mut peer = accept();
    assert_eq!(answer(first), Reply::Preparing {});
    assert_eq!(answer(request(&jobs, TIMEOUT)), Reply::Preparing {});
    let failure = json!({"reply":"error","message":"The copy in /home/ann/copies/c took too long."});
    write_frame(&mut peer, &failure).unwrap();
    let until = Instant::now() + TIMEOUT;
    let told = loop {
        match answer(request(&jobs, TIMEOUT)) {
            Reply::Preparing {} if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            reply => break reply,
        }
    };
    assert_eq!(told, error("The copy in ~/copies/c took too long."));
    let again = request(&jobs, TIMEOUT);
    write_frame(
        &mut accept(),
        &json!({"reply":"error","code":"working","message":"Busy"}),
    )
    .unwrap();
    assert_eq!(answer(again), Reply::Preparing {});
}

#[test]
fn work_that_ends_while_somebody_waits_to_ask_again_does_not_start_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    let jobs = Jobs::new(&path);
    for (reply, told) in [
        (Some(json!({"reply":"error","message":"Cancelled"})), "Cancelled"),
        (
            None,
            "Lever stopped before this finished. Check the project, then try again.",
        ),
    ] {
        let first = request(&jobs, TIMEOUT);
        let (mut peer, _) = listener.accept().unwrap();
        state_version(&mut peer, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
        read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(
            request(&jobs, TIMEOUT).recv_timeout(TIMEOUT).unwrap(),
            Reply::Preparing {}
        );
        if let Some(reply) = &reply {
            write_frame(&mut peer, reply).unwrap();
        }
        drop(peer);
        assert_eq!(first.recv_timeout(TIMEOUT).ok(), reply.map(|_| error(told)));
        assert_eq!(request(&jobs, TIMEOUT).recv_timeout(TIMEOUT).unwrap(), error(told));
    }
}

proptest! {
    #[test]
    fn runs_at_work_and_the_last_result_in_each_place_are_kept_within_a_limit(
        steps in prop::collection::vec((0..90u32, 0..40u32, prop::option::of(0..3u8), 0..3usize), 0..200)
    ) {
        let project = |id: &str| serde_json::from_value(json!({"id":id,"name":"P","primary":"/project"})).unwrap();
        let mut projects = Projects::at(Some("/home/ann".into()));
        projects.listed(vec![project("p")], Vec::new());
        let mut last = Vec::<(u32, (u32, Option<u8>), bool)>::new();
        for (id, action, copy, step) in steps {
            let place = last.iter().find(|known| known.0 == id).map_or((action, copy), |known| known.1);
            let finished = step == 2 || last.iter().any(|known| known.0 == id && known.2);
            let cwd = place.1.map_or("/project".into(), |copy| format!("/state/copies/c{copy}"));
            let run = serde_json::from_value(json!({"run_id":id.to_string(),"project":"p","script_id":place.0.to_string(),
                "name":"n","command":"c","cwd":cwd,"setup":false,"status":if finished {"failed"} else {["starting","running"][step.min(1)]},
                "elapsed_ms":1,"stdout":"","stderr":"","stdout_truncated":false,"stderr_truncated":false,
                "stdout_omitted_bytes":0,"stderr_omitted_bytes":0})).unwrap();
            let known = last.iter().position(|known| known.0 == id);
            if known.is_none_or(|at| !last[at].2) {
                if let Some(at) = known {
                    last.remove(at);
                }
                last.retain(|known| !(finished && known.2 && known.1 == place));
                last.push((id, place, finished));
            }
            projects.run(&run);
        }
        let shown = |finished: bool| {
            let runs = projects.runs.iter().filter(|run| run.status.finished() == finished);
            runs.map(|run| run.id.clone()).collect::<Vec<_>>()
        };
        let wanted = |finished: bool| {
            let runs = last.iter().filter(|known| known.2 == finished);
            runs.map(|known| known.0.to_string()).collect::<std::collections::BTreeSet<_>>()
        };
        prop_assert_eq!(shown(false).into_iter().collect::<std::collections::BTreeSet<_>>(), wanted(false));
        let results = shown(true);
        prop_assert_eq!(results.len(), wanted(true).len().min(RUNS));
        projects.listed(Vec::new(), Vec::new());
        prop_assert!(projects.runs.iter().all(|run| !run.status.finished()));
        prop_assert_eq!(projects.runs.len(), wanted(false).len());
    }

    #[test]
    fn a_message_never_names_a_folder_from_the_root(
        words in prop::collection::vec(("([a-z]{0,3}[:=,;(<{“'\\[])?", prop::sample::select(vec![
            "", "/home/ann/art", "/home/anna/x", "/etc/passwd", "/tmp", "file:///etc/x", "~/art", "and/or", "https://example.org/a"
        ])), 0..6)
    ) {
        let text = words.iter().map(|(before, path)| format!("{before}{path}")).collect::<Vec<_>>().join(" ");
        let shown = redact(&text, Path::new("/home/ann"));
        for folder in ["/home", "/etc", "/tmp"] {
            prop_assert!(!shown.contains(folder), "{}", shown);
        }
        if words.iter().all(|(before, path)| before.is_empty() && !path.starts_with(['/', 'f'])) {
            prop_assert_eq!(shown, text);
        }
    }
}

#[test]
fn a_project_kept_in_a_folder_named_copies_is_not_taken_for_a_copy_once_archived_or_removed() {
    let mut projects = Projects::at(Some("/home/ann".into()));
    let folder = "/home/ann/copies/garden";
    let project: ProjectSummary =
        serde_json::from_value(json!({"id":"p","name":"Garden","primary":folder,"archive":"a"})).unwrap();
    let run = |projects: &mut Projects, status: &str| {
        let run = serde_json::from_value(
            json!({"run_id":"r","project":"p","script_id":"s","name":"n","command":"c",
            "cwd":folder,"setup":false,"status":status,"elapsed_ms":1,"stdout":"","stderr":"","stdout_truncated":false,
            "stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0}),
        );
        projects.run(&run.unwrap()).unwrap().copy
    };
    projects.listed(vec![project.clone()], Vec::new());
    assert_eq!(run(&mut projects, "starting"), None);
    projects.listed(Vec::new(), Vec::new());
    assert_eq!(projects.runs.len(), 1);
    assert_eq!(run(&mut projects, "running"), None);
    projects.listed(Vec::new(), vec![project.clone()]);
    assert_eq!(run(&mut projects, "stopped"), None);
    projects.runs.clear();
    assert_eq!(run(&mut projects, "running"), None);
}
