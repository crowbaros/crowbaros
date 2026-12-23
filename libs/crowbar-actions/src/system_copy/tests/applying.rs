use super::super::*;
use super::fixture::{Fixture, fingerprint, put, set_mode};
use crate::error::ErrorKind;
use crowbar_ipc::root_helper::{MAX_APPLIED_FILES, RootAct, SystemCopyEdit};
use serde_json::json;

fn to_apply(fixture: &Fixture, id: &str, paths: &[&str], digest: &str) -> Result<RootAct, ActionError> {
    let args = SystemCopyApplyArgs {
        id: id.into(),
        paths: paths.iter().map(ToString::to_string).collect(),
        digest: digest.into(),
    };
    fixture.copies.to_apply(&args, &|| false)
}

#[test]
fn an_act_holds_the_chosen_files_whole_as_the_changes_gave_them() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/motd", "hello\n");
    put(&root, "etc/issue", "new\n");
    set_mode(root.join("etc/conf.d/limits"), 0o755);
    let real = fingerprint(fixture.system());
    let found = fixture.changes(&id);
    let act = to_apply(&fixture, &id, &["/etc/motd", "/etc/issue"], &found.digest).unwrap();
    let edit = |path: &str| {
        let change = found.changes.iter().find(|change| change.path == path).unwrap();
        SystemCopyEdit {
            path: path.into(),
            before: change.before.clone(),
            after: change.after.clone(),
        }
    };
    let edits = [edit("/etc/motd"), edit("/etc/issue")];
    assert_eq!(edits[0].before.as_ref().unwrap().text, "welcome\n");
    assert_eq!(edits[1].before, None);
    assert_eq!(act, RootAct::system_copy_apply(&edits));
    assert_eq!(fingerprint(fixture.system()), real);
}

#[test]
fn what_changed_since_or_cannot_be_applied_is_a_conflict_with_nothing_to_ask() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/motd", "hello\n");
    put(&root, "etc/passwd", "me::0:0::/:/bin/sh\n");
    set_mode(&root, 0o700);
    let digest = fixture.changes(&id).digest;
    for path in ["/", "/etc/passwd", "/etc/hosts", "/etc/missing", "etc/motd"] {
        let refused = to_apply(&fixture, &id, &["/etc/motd", path], &digest).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Conflict, "{path}");
        let named = format!("{path} cannot be applied.");
        assert!(refused.message.starts_with(&named), "{}", refused.message);
    }
    for paths in [
        &[][..],
        &["/etc/motd", "/etc/motd"],
        &["/etc/motd"; MAX_APPLIED_FILES + 1],
    ] {
        let refused = to_apply(&fixture, &id, paths, &digest).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput);
    }
    assert!(to_apply(&fixture, &id, &["/etc/motd"], &digest).is_ok());
    put(&root, "etc/issue", "another\n");
    let refused = to_apply(&fixture, &id, &["/etc/motd"], &digest).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
}

#[test]
fn more_text_than_a_request_holds_is_refused_and_not_cut() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let names = ["a", "b", "c", "d"].map(|name| format!("/etc/{name}"));
    for name in &names {
        put(&fixture.root_of(&id), &name[1..], "a".repeat(32 << 10));
    }
    let digest = fixture.changes(&id).digest;
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    let refused = to_apply(&fixture, &id, &paths, &digest).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::InvalidInput);
    assert!(refused.message.contains("Choose fewer"), "{}", refused.message);
    assert!(to_apply(&fixture, &id, &paths[..3], &digest).is_ok());
}

#[test]
fn an_answer_the_root_helper_never_gives_is_not_taken_for_one() {
    let read = |answer| serde_json::from_value::<AppliedChanges>(answer);
    assert!(read(json!({"record": "a-0123abcz", "changed": ["/etc/motd"]})).is_ok());
    assert!(read(json!({"ok": true})).is_err());
}
