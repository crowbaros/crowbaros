use super::super::fulcrum::AskOutcome;
use super::super::system_files::SystemFiles;
use super::super::system_files::tests::{FIRST, Machine};
use super::{FakeBackend, PERSON_UID, exchange_pair, exchange_stream, person_cred, thread_cred};
use crowbar_ipc::root_helper::{
    AskAct, CallerIdentity, RootAct, RootErrorCode, RootReply, RootRequest, ServiceAct, SystemFilesInstalled,
};

const THREAD: &str = "0::/crowbar-lever/threads/t-0123456789ab\n";
const PERSON: &str = "0::/user.slice/user-1003.slice\n";

fn on(machine: &Machine, cgroup: &str, answer: AskOutcome) -> FakeBackend {
    let mut backend = FakeBackend::new(cgroup);
    backend.system_files = SystemFiles::under(machine.dir.path());
    backend.ask_outcome = answer;
    backend
}

fn act(act: RootAct) -> RootRequest {
    RootRequest::Act { act, thread_id: None }
}

fn titles(backend: &FakeBackend) -> Vec<String> {
    let asked = backend.asked_acts.lock().unwrap();
    let text = asked.iter().map(AskAct::text);
    text.map(|text| text.lines().next().unwrap().to_string()).collect()
}

fn installed(backend: &FakeBackend) -> SystemFilesInstalled {
    let request = act(RootAct::system_files_installed("example"));
    match exchange_pair(person_cred(), PERSON_UID, backend, request).unwrap() {
        RootReply::Ok { result } => serde_json::from_value(result).unwrap(),
        other => panic!("not answered: {other:?}"),
    }
}

#[test]
fn a_no_changes_nothing_and_a_yes_puts_the_files_in_place_which_no_ask_is_needed_to_see() {
    let machine = Machine::new();
    let request = act(RootAct::system_files_install(&machine.list("1", FIRST)));

    let backend = on(&machine, THREAD, AskOutcome::Refused);
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, request.clone()).unwrap();
    assert!(
        matches!(
            &reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ),
        "{reply:?}"
    );
    assert!(machine.is_untouched());
    assert_eq!(titles(&backend), ["Install Example 1 for the whole machine"]);
    let thread_id = "t-0123456789ab".to_string();
    assert_eq!(backend.asked_as(), [CallerIdentity::Thread { thread_id }]);
    assert_eq!(installed(&backend), SystemFilesInstalled::default());

    let backend = on(&machine, PERSON, AskOutcome::Approved);
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert!(machine.holds(FIRST));
    assert_eq!(installed(&backend).app.unwrap().in_place.as_ref().unwrap().version, "1");

    let remove = act(RootAct::system_files_remove("example"));
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, remove).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert!(machine.is_untouched());
    assert_eq!(titles(&backend).len(), 2, "to see what is there took no ask");
    let ops: Vec<_> = backend
        .events()
        .into_iter()
        .map(|event| (event.op, event.outcome))
        .collect();
    for op in [
        "act:system-files.install",
        "act:system-files.remove",
        "act:system-files.installed",
    ] {
        assert!(ops.contains(&(op.into(), "ok".into())), "{ops:?}");
    }
}

#[test]
fn a_request_that_differs_from_the_list_never_reaches_the_ask() {
    let machine = Machine::new();
    let mut listed = machine.list("1", FIRST);
    listed.files[0].sha256 = "0".repeat(64);
    let backend = on(&machine, PERSON, AskOutcome::Approved);
    let request = act(RootAct::system_files_install(&listed));
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
    let RootReply::Error { message, .. } = reply else {
        panic!("not refused: {reply:?}");
    };
    assert!(
        message.starts_with("These are not the files CrowbarOS lists"),
        "{message}"
    );
    assert!(titles(&backend).is_empty());
    assert!(machine.is_untouched());
}

#[test]
fn one_yes_covers_packages_services_commands_and_files_in_the_order_they_were_asked_in() {
    let machine = Machine::new();
    let command = RootAct::Command {
        argv: vec!["/usr/bin/true".into()],
        cwd: "/".into(),
    };
    let request = RootRequest::Batch {
        acts: vec![
            RootAct::software_install(&["tor".into()], Some(false)),
            RootAct::service(ServiceAct::Enable, "tor"),
            command,
            RootAct::system_files_install(&machine.list("1", FIRST)),
        ],
        thread_id: None,
    };
    for (answer, ran) in [(AskOutcome::Refused, 0), (AskOutcome::Approved, 4)] {
        let backend = on(&machine, PERSON, answer);
        let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request.clone()).unwrap();
        assert_eq!(matches!(reply, RootReply::Ok { .. }), ran > 0, "{reply:?}");
        assert_eq!(machine.is_untouched(), ran == 0);
        assert_eq!(backend.executed().len(), ran);
        assert_eq!(titles(&backend), ["4 acts as root, in 6 parts"]);
        let text = backend.asked_acts.lock().unwrap()[0].text();
        for part in [
            "1. Install software\n",
            "2. Turn on a service\n",
            "3. Run a command as root\n",
            "4. Install Example 1 for the whole machine\n",
            "5. Example: files with a group's permissions\n",
            "6. Example: files and their permissions\n",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
    }
    assert!(machine.holds(FIRST));
}

#[test]
fn one_ask_shows_an_app_s_void_packages_and_every_file_of_it() {
    let machine = Machine::new();
    let packages = RootAct::software_install(&["libnotify".into()], Some(false));
    let request = RootRequest::Batch {
        acts: vec![packages, RootAct::system_files_install(&machine.list("1", FIRST))],
        thread_id: None,
    };
    let backend = on(&machine, PERSON, AskOutcome::Approved);
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request.clone()).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    assert!(machine.holds(FIRST));
    let asked = backend.asked_acts.lock().unwrap();
    assert_eq!(asked.len(), 1);
    let text = asked[0].text();
    for part in [
        "2 acts as root, in 4 parts\n1. Install software\n",
        "3. Example: files with a group's permissions\n",
        "2. Install Example 1 for the whole machine\n",
        "2755, example: helper",
        "0644: lib/a/one.so",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }

    let RootRequest::Batch { acts, .. } = request else {
        unreachable!()
    };
    let many = vec![acts[0].clone(); 30].into_iter().chain([acts[1].clone()]).collect();
    let request = RootRequest::Batch {
        acts: many,
        thread_id: None,
    };
    let backend = on(&machine, PERSON, AskOutcome::Approved);
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
    let RootReply::Error { message, .. } = reply else {
        panic!("not refused: {reply:?}");
    };
    assert_eq!(message, "The act has 33 parts to show, more than the 32 one ask holds.");
}
