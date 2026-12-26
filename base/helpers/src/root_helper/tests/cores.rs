use super::super::acts::{CoreAct, ResolvedAct};
use super::super::exec::{copy_core, run_as_person};
use super::super::fulcrum::AskOutcome;
use super::{FakeBackend, PERSON_HOME, PERSON_UID, exchange_pair, exchange_stream, person_cred};
use crowbar_ipc::root_helper::{ActRow, ActWords, AskAct, CoreCopy, RootAct, RootErrorCode, RootReply, RootRequest};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const CORE: &str = "core.crowbar-lever.812.1765300000";

fn ask_for(name: &str) -> RootRequest {
    RootRequest::Act {
        act: RootAct::diagnostics_core(name),
        thread_id: None,
    }
}

#[test]
fn the_ask_names_the_core_its_program_its_size_where_the_copy_goes_and_what_a_core_holds() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, ask_for(CORE)).unwrap();
    assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
    let copy = format!("{PERSON_HOME}/.cache/crowbaros/cores/{CORE}");
    assert_eq!(
        backend.asked_acts.lock().unwrap().as_slice(),
        [AskAct::One(ActWords {
            title: "Copy a core dump".into(),
            sentence: Some(
                "Programs running as you can read the copy, the Agent among them. A core holds what its program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring.".into()
            ),
            rows: vec![
                ActRow::machine("Core", CORE),
                ActRow::machine("Program", "crowbar-lever"),
                ActRow::words("Size", "3.0 MiB (3145728 bytes)"),
                ActRow::machine("Copy to", copy.clone()),
            ],
        })]
    );
    assert_eq!(
        backend.executed(),
        [ResolvedAct::Core(CoreAct {
            name: CORE.into(),
            program: "crowbar-lever".into(),
            bytes: 3 << 20,
            copy,
        })]
    );
    assert!(
        backend
            .events()
            .iter()
            .any(|event| event.op == "act:diagnostics.core" && event.outcome == "ok")
    );
}

#[test]
fn a_core_base_does_not_have_or_a_name_that_is_no_cores_is_refused_before_any_ask() {
    for name in [
        "core.crowbar-shell.1.1765300000",
        "core.../../etc/shadow.1.2",
        "../../etc/shadow",
        "core.crowbar-lever.812.1765300000.part",
        "",
    ] {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let reply = exchange_pair(person_cred(), PERSON_UID, &backend, ask_for(name)).unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                }
            ),
            "{name:?}: {reply:?}"
        );
        assert!(backend.asked_acts.lock().unwrap().is_empty(), "{name:?}");
        assert!(backend.executed().is_empty(), "{name:?}");
    }
}

fn core_in(cores: &std::path::Path, copy: &std::path::Path) -> CoreAct {
    std::fs::write(cores.join(CORE), b"\x7fELF and the rest of the core").unwrap();
    CoreAct {
        name: CORE.into(),
        program: "crowbar-lever".into(),
        bytes: 29,
        copy: copy.to_string_lossy().into_owned(),
    }
}

#[test]
fn the_copy_is_made_by_the_person_with_the_folders_over_it_and_only_they_may_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    let copy = dir.path().join("home/.cache/crowbaros/cores").join(CORE);
    let core = core_in(&cores, &copy);
    let made_as_person = std::cell::RefCell::new(Vec::new());
    let result = copy_core(&core, &cores, &|command: &mut Command| {
        made_as_person.borrow_mut().push(command.get_program().to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(
        made_as_person.borrow().as_slice(),
        ["/usr/bin/install", "/usr/bin/rm", "/usr/bin/dd", "/usr/bin/mv"]
    );
    assert_eq!(
        serde_json::from_value::<CoreCopy>(result).unwrap(),
        CoreCopy {
            core: CORE.into(),
            program: "crowbar-lever".into(),
            path: copy.to_string_lossy().into_owned(),
            bytes: 29,
        }
    );
    assert_eq!(std::fs::read(&copy).unwrap(), b"\x7fELF and the rest of the core");
    assert_eq!(
        std::fs::metadata(copy.parent().unwrap()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

fn parts_beside(copy: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(copy.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".part"))
        .collect()
}

#[test]
fn a_link_or_a_file_at_the_copys_path_is_replaced_and_never_written_through() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    let folder = dir.path().join("copies");
    std::fs::create_dir(&folder).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::write(&elsewhere, b"left as it was").unwrap();
    let copy = folder.join(CORE);
    std::os::unix::fs::symlink(&elsewhere, &copy).unwrap();
    let core = core_in(&cores, &copy);
    copy_core(&core, &cores, &|_: &mut Command| Ok(())).unwrap();
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"left as it was");
    assert!(std::fs::symlink_metadata(&copy).unwrap().is_file());
    assert_eq!(std::fs::read(&copy).unwrap(), b"\x7fELF and the rest of the core");
    assert!(parts_beside(&copy).is_empty());
}

#[test]
fn a_part_left_by_an_earlier_copy_is_cleared_first() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    let copy = dir.path().join("copies").join(CORE);
    std::fs::create_dir(copy.parent().unwrap()).unwrap();
    std::fs::write(copy.parent().unwrap().join(format!(".{CORE}.part")), b"half").unwrap();
    let core = core_in(&cores, &copy);
    copy_core(&core, &cores, &|_: &mut Command| Ok(())).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"\x7fELF and the rest of the core");
    assert!(parts_beside(&copy).is_empty());
}

#[test]
fn a_core_of_another_size_than_the_ask_showed_is_not_put_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    let copy = dir.path().join("copies").join(CORE);
    let core = CoreAct {
        bytes: 4096,
        ..core_in(&cores, &copy)
    };
    let err = copy_core(&core, &cores, &|_: &mut Command| Ok(())).unwrap_err();
    assert_eq!(err.0, RootErrorCode::Conflict);
    assert!(err.1.contains("holds 29 bytes, and the ask showed 4096"), "{}", err.1);
    assert!(!copy.parent().unwrap().exists());
}

#[test]
fn a_link_in_place_of_a_core_is_never_followed() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    std::fs::write(dir.path().join("secret"), b"not a core").unwrap();
    let copy = dir.path().join("copy");
    let core = CoreAct {
        name: CORE.into(),
        program: "crowbar-lever".into(),
        bytes: 10,
        copy: copy.to_string_lossy().into_owned(),
    };
    std::os::unix::fs::symlink(dir.path().join("secret"), cores.join(CORE)).unwrap();
    let err = copy_core(&core, &cores, &|_: &mut Command| Ok(())).unwrap_err();
    assert_eq!(err.0, RootErrorCode::InvalidInput);
    assert!(!copy.exists());
}

#[test]
fn a_core_gone_since_the_ask_says_so_and_copies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("copy");
    let core = CoreAct {
        name: CORE.into(),
        program: "crowbar-lever".into(),
        bytes: 10,
        copy: copy.to_string_lossy().into_owned(),
    };
    let err = copy_core(&core, dir.path(), &|_: &mut Command| Ok(())).unwrap_err();
    assert_eq!(err.0, RootErrorCode::InvalidInput);
    assert!(err.1.contains(CORE), "{}", err.1);
    assert!(!copy.exists());
}

#[test]
fn a_copy_the_person_cannot_write_fails_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let cores = dir.path().join("cores");
    std::fs::create_dir(&cores).unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let core = core_in(&cores, &locked.join("sub").join(CORE));
    let err = copy_core(&core, &cores, &|_: &mut Command| Ok(())).unwrap_err();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(err.0, RootErrorCode::IoError);
    assert!(err.1.starts_with("The core was not copied: "), "{}", err.1);
    assert!(!locked.join("sub").exists());
}

#[test]
fn a_step_of_the_copy_that_runs_past_its_deadline_is_ended_with_what_it_began() {
    let mut stalled = Command::new("/bin/sh");
    stalled.args(["-c", "sleep 30 & sleep 30"]);
    let started = std::time::Instant::now();
    let err = run_as_person(
        stalled,
        None,
        &|_: &mut Command| Ok(()),
        std::time::Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(err.0, RootErrorCode::IoError);
    assert!(err.1.contains("ran past 0 seconds and was ended"), "{}", err.1);
}

#[test]
fn a_step_whose_errors_a_program_outside_its_group_holds_open_still_ends_by_its_deadline() {
    let mut held = Command::new("/bin/sh");
    held.args(["-c", "setsid sleep 30 & sleep 30"]);
    let started = std::time::Instant::now();
    let err = run_as_person(
        held,
        None,
        &|_: &mut Command| Ok(()),
        std::time::Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    assert!(err.1.contains("ran past 0 seconds and was ended"), "{}", err.1);
}
