use super::*;
use crowbar_ipc::root_helper::{
    ActRow, AskAct, CallerIdentity, FulcrumAskRequest, GroupProgram, ListedPackage, ListedRelease,
    MAX_ACTS_BESIDE_SYSTEM_FILES, MAX_BATCH_ACTS, MAX_GROUP_PROGRAMS, MAX_PACKAGES_PER_ACT, MAX_REQUEST_FRAME,
    MAX_SYSTEM_FILES, RootAct, ServiceAct, SystemFile, SystemFileMode,
};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::process::Command;
use tempfile::TempDir;

use crate::programs::tests::Running;
use crate::root_helper::acts::ResolvedAct;
use crate::root_helper::plan::ResolvedPlan;
use crate::root_helper::{MAX_FULCRUM_ACT_BYTES, MAX_FULCRUM_FRAME};

pub(super) struct StandInGroups {
    pub(super) root: PathBuf,
}

fn ordinary_gid(path: &Path) -> u32 {
    fs::metadata(path).unwrap().gid().max(1000)
}

impl StandInGroups {
    fn change(&self, change: impl Fn(&str) -> String) -> Result<(), String> {
        let path = self.root.join("etc/group");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, change(&text)).map_err(|error| error.to_string())
    }
}

impl GroupTools for StandInGroups {
    fn add(&self, name: &str) -> Result<(), String> {
        let gid = ordinary_gid(&self.root);
        self.change(|text| format!("{text}{name}:x:{gid}:\n"))
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        let line = format!("{name}:");
        self.change(|text| {
            text.lines()
                .filter(|kept| !kept.starts_with(&line))
                .map(|kept| format!("{kept}\n"))
                .collect()
        })
    }
}

struct NoGroups;

impl GroupTools for NoGroups {
    fn add(&self, _: &str) -> Result<(), String> {
        Err("the group file is locked".into())
    }

    fn remove(&self, _: &str) -> Result<(), String> {
        Err("the group file is locked".into())
    }
}

type Contents = &'static [(&'static str, bool, &'static str)];

pub(in crate::root_helper) const FIRST: Contents = &[
    ("example", true, "first"),
    ("helper", true, "helps"),
    ("lib/a/one.so", false, "one"),
];
const SECOND: Contents = &[
    ("example", true, "second"),
    ("helper", true, "helps more"),
    ("lib/two.so", false, "two"),
];

pub(in crate::root_helper) struct Machine {
    pub(in crate::root_helper) dir: TempDir,
    files: SystemFiles,
}

impl Machine {
    pub(in crate::root_helper) fn new() -> Self {
        Self::on(tempfile::tempdir().unwrap())
    }

    fn on(dir: TempDir) -> Self {
        for folder in ["root/opt", "root/etc", "rules", "staged"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        for folder in ["root", "root/opt", "root/etc"] {
            fs::set_permissions(dir.path().join(folder), Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(dir.path().join("root/etc/group"), "root:x:0:\nwheel:x:4:crowbar\n").unwrap();
        fs::write(
            dir.path().join("root/etc/passwd"),
            "root:x:0:0::/root:/bin/sh\ncrowbar:x:1003:100::/home/crowbar:/bin/sh\n",
        )
        .unwrap();
        Self {
            files: SystemFiles::under(dir.path()),
            dir,
        }
    }

    pub(in crate::root_helper) fn list(&self, version: &str, contents: Contents) -> SystemFilesRequest {
        let from = self.dir.path().join("staged").join(version);
        let listed = contents.iter().map(|(path, is_program, text)| {
            let at = from.join(path);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(&at, text).unwrap();
            let sha256 = place::sha256_of(text).unwrap();
            SystemFile::of_root((*path).to_string(), *is_program, sha256)
        });
        let mut rule = SystemFilesRule {
            title: "Example".into(),
            folder: "/opt/Example".into(),
            special: BTreeMap::from([(
                "helper".to_string(),
                GroupProgram {
                    mode: SystemFileMode::GroupProgram,
                    group: "example".into(),
                },
            )]),
            release: ListedRelease {
                version: version.into(),
                packages: BTreeMap::from([(
                    "example".to_string(),
                    ListedPackage {
                        version: version.into(),
                        path: "example.deb".into(),
                        sha256: "0".repeat(64),
                        bytes: 1,
                    },
                )]),
                files: contents.len(),
                bytes: contents.iter().map(|(.., text)| text.len() as u64).sum(),
                list_sha256: String::new(),
            },
        };
        let files = rule.arranged(listed.collect());
        rule.release.list_sha256 = place::sha256_of(&list_text(&files)).unwrap();
        self.write_rule("example", &rule);
        SystemFilesRequest {
            name: "example".into(),
            version: version.into(),
            from: from.to_string_lossy().into_owned(),
            files,
        }
    }

    fn write_rule(&self, name: &str, rule: &SystemFilesRule) {
        let path = self.dir.path().join(format!("rules/{name}.json"));
        fs::write(path, serde_json::to_string(rule).unwrap()).unwrap();
    }

    fn asked(&self, request: &SystemFilesRequest) -> Result<SystemFilesAct, Refusal> {
        self.files
            .resolve(RootAction::SystemFilesInstall, &serde_json::json!(request))
    }

    fn removal(&self) -> Result<SystemFilesAct, Refusal> {
        self.files
            .resolve(RootAction::SystemFilesRemove, &serde_json::json!({"name": "example"}))
    }

    fn run(&self, act: &SystemFilesAct) -> Result<SystemFilesChange, Refusal> {
        self.files.run(act, &mut |_| {})
    }

    fn run_and_say(&self, act: &SystemFilesAct) -> (Result<SystemFilesChange, Refusal>, Vec<String>) {
        let mut said = Vec::new();
        (self.files.run(act, &mut |text| said.push(text)), said)
    }

    fn put(&self, version: &str, contents: Contents) {
        let request = self.list(version, contents);
        self.run(&self.asked(&request).unwrap()).unwrap();
    }

    fn target(&self) -> PathBuf {
        self.dir.path().join("root/opt/Example")
    }

    pub(in crate::root_helper) fn holds(&self, contents: Contents) -> bool {
        let is_file = |path: &str, is_program: bool, text: &str| {
            let at = self.target().join(path);
            let mode = match (path, is_program) {
                ("helper", _) => 0o2755,
                (_, true) => 0o755,
                (_, false) => 0o644,
            };
            fs::read_to_string(&at).is_ok_and(|held| held == text)
                && fs::metadata(&at).unwrap().permissions().mode() & 0o7777 == mode
        };
        let paths = contents.iter().map(|(path, ..)| *path).collect();
        contents
            .iter()
            .all(|(path, is_program, text)| is_file(path, *is_program, text))
            && place::others(&self.target(), &paths, 0).unwrap() == Some(Vec::new())
    }

    fn aside(&self) -> PathBuf {
        self.target().with_file_name(".crowbar-example")
    }

    fn record(&self, name: &str) -> PathBuf {
        self.dir.path().join("state/system-files").join(name)
    }

    fn groups(&self) -> String {
        fs::read_to_string(self.dir.path().join("root/etc/group")).unwrap()
    }

    fn told_of(&self, name: &str) -> Result<SystemFilesInstalled, Refusal> {
        self.files.installed(&json!({ ARG_NAME: name }))
    }

    fn installed(&self) -> Vec<(Option<String>, bool)> {
        let app = self.told_of("example").unwrap().app.into_iter();
        app.map(|app| (app.in_place.map(|there| there.version), app.changing))
            .collect()
    }

    pub(in crate::root_helper) fn is_untouched(&self) -> bool {
        let empty = |folder: &str| fs::read_dir(self.dir.path().join(folder)).map_or(0, Iterator::count) == 0;
        empty("root/opt") && empty("state/system-files") && !self.groups().contains("example")
    }
}

#[test]
fn a_release_is_put_in_place_replaced_and_removed_with_its_group_and_its_record() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    assert!(machine.is_untouched(), "asking changes nothing");
    let change = machine.run(&act).unwrap();
    assert_eq!(
        (change.action.as_str(), change.version.as_deref()),
        ("install", Some("1"))
    );
    assert!(machine.holds(FIRST));
    let gid = ordinary_gid(&machine.target());
    assert_eq!(
        machine.groups(),
        format!("root:x:0:\nwheel:x:4:crowbar\nexample:x:{gid}:\n")
    );
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);

    machine.put("2", SECOND);
    assert!(machine.holds(SECOND));
    assert_eq!(fs::read_dir(machine.target().parent().unwrap()).unwrap().count(), 1);

    let removal = machine.removal().unwrap();
    let change = machine.run(&removal).unwrap();
    assert_eq!(
        (change.action.as_str(), change.version.as_deref()),
        ("remove", Some("2"))
    );
    assert!(machine.is_untouched());
    assert_eq!(machine.installed(), []);
    assert!(machine.removal().unwrap_err().1.contains("no files in place"));
}

#[test]
fn what_is_not_the_list_crowbaros_ships_is_refused_before_any_ask() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let refused = |change: &dyn Fn(&mut SystemFilesRequest)| {
        let mut request = request.clone();
        change(&mut request);
        let (_, message) = machine.asked(&request).unwrap_err();
        assert!(machine.is_untouched());
        message
    };
    let another = refused(&|request| request.files[0].sha256 = "0".repeat(64));
    assert_eq!(
        another,
        "These are not the files CrowbarOS lists for Example 1: its SHA-256 is another."
    );
    assert!(refused(&|request| request.files[0].mode = SystemFileMode::File).contains("SHA-256"));
    assert!(refused(&|request| request.files[0].path = "exbmple".into()).contains("SHA-256"));
    assert!(refused(&|request| request.files[0].mode = SystemFileMode::GroupProgram).contains("may not go there"));
    assert!(refused(&|request| request.files[1].group = "wheel".into()).contains("may not go there"));
    assert!(refused(&|request| request.files[0].path = "../x".into()).contains("may not go there"));
    assert!(refused(&|request| drop(request.files.pop())).contains("3 files are listed"));
    assert!(refused(&|request| request.version = "2".into()).contains("not of version '2'"));
    assert!(refused(&|request| request.name = "other".into()).contains("lists no files for 'other'"));
    assert!(refused(&|request| request.name = "../rules/example".into()).contains("lists no files"));
    assert!(refused(&|request| request.from = "staged/1".into()).contains("absolute path"));
    assert!(refused(&|request| request.from = "/".into()).contains("not the person's own"));

    let mut asks_setuid = serde_json::json!(request);
    asks_setuid["files"][0]["mode"] = "4755".into();
    let refusal = machine.files.resolve(RootAction::SystemFilesInstall, &asks_setuid);
    assert_eq!(refusal.unwrap_err().0, RootErrorCode::InvalidInput);
}

#[test]
fn a_staged_file_that_is_a_link_a_pipe_or_behind_a_linked_folder_is_not_read() {
    let ways: [fn(&Path); 3] = [
        |staged| {
            fs::remove_file(staged.join("example")).unwrap();
            fs::write(staged.join("elsewhere"), "first").unwrap();
            std::os::unix::fs::symlink("elsewhere", staged.join("example")).unwrap();
        },
        |staged| {
            fs::remove_file(staged.join("example")).unwrap();
            let made = std::process::Command::new("mkfifo")
                .arg(staged.join("example"))
                .status();
            assert!(made.unwrap().success());
        },
        |staged| {
            fs::rename(staged.join("lib"), staged.join("real")).unwrap();
            std::os::unix::fs::symlink("real", staged.join("lib")).unwrap();
        },
    ];
    for change in ways {
        let machine = Machine::new();
        let request = machine.list("1", FIRST);
        let act = machine.asked(&request).unwrap();
        change(Path::new(&request.from));
        assert!(
            machine
                .asked(&request)
                .unwrap_err()
                .1
                .contains("The files of Example 1 cannot be used")
        );
        let (_, message) = machine.run(&act).unwrap_err();
        assert!(message.ends_with("/opt/Example is as it was."), "{message}");
        assert!(machine.is_untouched());
    }
}

#[test]
fn a_file_changed_after_the_ask_leaves_the_app_that_was_there() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let request = machine.list("2", SECOND);
    let act = machine.asked(&request).unwrap();
    fs::write(Path::new(&request.from).join("lib/two.so"), "own").unwrap();
    let (code, message) = machine.run(&act).unwrap_err();
    assert_eq!(code, RootErrorCode::IoError);
    assert_eq!(
        message,
        "Example 2 was not put in place: lib/two.so is not the file CrowbarOS lists. /opt/Example is as it was."
    );
    assert!(machine.holds(FIRST));
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);
    assert_eq!(fs::read_dir(machine.target().parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn files_larger_than_the_listed_ones_are_not_copied_and_so_never_hashed() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    fs::write(Path::new(&request.from).join("lib/a/one.so"), "on").unwrap();
    assert!(
        machine
            .asked(&request)
            .unwrap_err()
            .1
            .contains("they are 12 bytes, not the 13")
    );
    let grown = fs::File::options()
        .write(true)
        .open(Path::new(&request.from).join("lib/a/one.so"));
    grown.unwrap().set_len(1 << 40).unwrap();
    let (_, message) = machine.asked(&request).unwrap_err();
    assert!(message.contains("they are more than the 13 bytes"), "{message}");
    let staged = Staged::open(Path::new(&request.from), machine.files.person).unwrap();
    let aside = machine.dir.path().join("aside");
    let refusal = staged.copy(&request.files, 13, &aside, Deadline::NONE).unwrap_err();
    assert_eq!(refusal.to_string(), "they are more than the 13 bytes CrowbarOS lists");
    assert!(!aside.join("lib/a/one.so").exists());
    let (_, message) = machine.run(&act).unwrap_err();
    assert!(message.ends_with("/opt/Example is as it was."), "{message}");
    assert!(machine.is_untouched());
}

#[test]
fn a_folder_crowbaros_did_not_put_there_is_left_alone() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    fs::create_dir(machine.target()).unwrap();
    fs::write(machine.target().join("mine"), "mine").unwrap();
    for refusal in [machine.asked(&request).unwrap_err(), machine.run(&act).unwrap_err()] {
        assert_eq!(refusal.0, RootErrorCode::Conflict);
        assert!(refusal.1.contains("did not put it there"), "{refusal:?}");
    }
    assert_eq!(fs::read_to_string(machine.target().join("mine")).unwrap(), "mine");
}

#[test]
fn a_file_someone_added_is_named_in_the_ask_and_one_added_after_it_stops_the_act() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    fs::write(machine.target().join("lib/added"), "x").unwrap();
    let update = machine.list("2", SECOND);
    for act in [machine.asked(&update).unwrap(), machine.removal().unwrap()] {
        assert_eq!(act.others, ["lib/added"]);
        let text = ResolvedAct::SystemFiles(Box::new(act)).ask().text();
        assert!(text.contains("Example: files not in CrowbarOS's list"), "{text}");
        assert!(text.contains("Removes: lib/added"), "{text}");
    }
    let act = machine.removal().unwrap();
    fs::write(machine.target().join("another"), "x").unwrap();
    let (code, message) = machine.run(&act).unwrap_err();
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(message.contains("changed since the ask"), "{message}");
    assert!(machine.target().join("another").exists());
    machine.run(&machine.removal().unwrap()).unwrap();
    assert!(machine.is_untouched());

    machine.put("1", FIRST);
    for number in 0..=MAX_OTHERS {
        fs::write(machine.target().join(format!("added-{number}")), "x").unwrap();
    }
    assert!(machine.removal().unwrap_err().1.contains("holds more than 128 files"));
}

fn group_rows(act: &SystemFilesAct) -> Vec<String> {
    let rows = act.what_changes().rows.into_iter();
    rows.filter(|row| row.label.ends_with("the group"))
        .map(|row| format!("{}: {}", row.label, row.value))
        .collect()
}

#[test]
fn a_group_of_the_system_s_or_with_members_is_never_given_to_an_app() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    let file = machine.dir.path().join("root/etc/group");
    let accounts = machine.dir.path().join("root/etc/passwd");
    for (line, account, why) in [
        ("example:x:901:\n", "", "its ID is 901, one of the system's"),
        ("example:x:1005:crowbar\n", "", "someone is a member"),
        ("example:x:1005:\nother:x:1005:crowbar\n", "", "someone is a member"),
        (
            "example:x:1005:\n",
            "example:x:1005:1005::/home/example:/bin/sh\n",
            "someone is a member",
        ),
    ] {
        fs::write(&file, line).unwrap();
        fs::write(&accounts, account).unwrap();
        let (code, message) = machine.asked(&request).unwrap_err();
        assert_eq!(code, RootErrorCode::Conflict);
        assert!(message.contains(why), "{message}");
        assert!(machine.run(&act).unwrap_err().1.contains(why));
        assert!(!machine.target().exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), line);
    }
    fs::write(&accounts, "").unwrap();
    fs::write(&file, "example:x:1005:\n").unwrap();
    assert!(machine.run(&act).unwrap_err().1.contains("changed since the ask"));
    assert!(!machine.target().exists());
}

#[test]
fn an_update_names_the_group_it_removes_and_the_one_it_adds() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let mut request = machine.list("2", SECOND);
    let mut rule = SystemFilesRule::read(&machine.dir.path().join("rules"), "example")
        .unwrap()
        .unwrap();
    rule.special.get_mut("helper").unwrap().group = "another".into();
    request.files = rule.arranged(request.files);
    rule.release.list_sha256 = place::sha256_of(&list_text(&request.files)).unwrap();
    machine.write_rule("example", &rule);
    let act = machine.asked(&request).unwrap();
    assert_eq!(
        group_rows(&act),
        ["Adds the group: another", "Removes the group: example"]
    );
    machine.run(&act).unwrap();
    assert!(machine.groups().contains("another:") && !machine.groups().contains("example:"));
}

#[test]
fn a_group_that_was_there_or_that_is_no_longer_the_app_s_alone_stays() {
    let machine = Machine::new();
    let gid = ordinary_gid(machine.target().parent().unwrap());
    machine.files.groups.add("example").unwrap();
    let act = machine.asked(&machine.list("1", FIRST)).unwrap();
    assert_eq!(group_rows(&act), ["Uses the group: example"]);
    machine.run(&act).unwrap();
    machine.run(&machine.removal().unwrap()).unwrap();
    assert!(machine.groups().contains(&format!("example:x:{gid}:\n")));

    for (now, why) in [
        (format!("example:x:{gid}:crowbar"), "someone is a member"),
        ("example:x:901:".into(), "its ID is 901, one of the system's"),
    ] {
        let machine = Machine::new();
        machine.put("1", FIRST);
        let changed = machine.groups().replace(&format!("example:x:{gid}:"), &now);
        let shown_as_going = machine.removal().unwrap();
        assert_eq!(group_rows(&shown_as_going), ["Removes the group: example"]);
        fs::write(machine.dir.path().join("root/etc/group"), &changed).unwrap();
        let act = machine.removal().unwrap();
        assert_eq!(group_rows(&act), [format!("Keeps the group: example, since {why}")]);
        let (change, said) = machine.run_and_say(&shown_as_going);
        assert_eq!(change.unwrap().kept_groups[0].name, "example");
        assert_eq!(
            said,
            [
                "Removed /opt/Example.".to_string(),
                format!("The group example stays: {why}.")
            ]
        );
        assert_eq!(machine.groups(), changed);
        assert_eq!(machine.installed(), []);
    }
}

#[test]
fn a_group_that_cannot_be_made_puts_nothing_in_place_and_one_that_cannot_be_removed_stays() {
    let mut machine = Machine::new();
    let act = machine.asked(&machine.list("1", FIRST)).unwrap();
    machine.files.groups = Box::new(NoGroups);
    assert_eq!(
        machine.run(&act).unwrap_err().1,
        "The group example could not be made: the group file is locked. /opt/Example is as it was."
    );
    assert!(machine.is_untouched());

    machine.files = SystemFiles::under(machine.dir.path());
    machine.run(&act).unwrap();
    machine.files.groups = Box::new(NoGroups);
    let change = machine.run(&machine.removal().unwrap()).unwrap();
    let kept = SystemFilesGroupKept {
        name: "example".into(),
        why: "the group file is locked".into(),
    };
    assert_eq!(change.kept_groups, [kept]);
    assert!(!machine.target().exists());
    assert_eq!(machine.installed(), []);
    assert!(machine.groups().contains("example:"));
}

#[test]
fn a_record_that_cannot_be_read_is_an_error_and_never_no_app() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let request = machine.list("2", SECOND);
    fs::write(machine.dir.path().join("state/system-files/example.json"), "{}").unwrap();
    for refusal in [
        machine.told_of("example").unwrap_err(),
        machine.removal().unwrap_err(),
        machine.asked(&request).unwrap_err(),
    ] {
        assert!(refusal.1.contains("example.json cannot be read"), "{refusal:?}");
    }
    machine.files.recover();
    assert!(machine.holds(FIRST));
}

fn break_another_app_s_record(machine: &Machine) -> PathBuf {
    let other = machine.record("another.json");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::set_permissions(other.parent().unwrap(), Permissions::from_mode(0o700)).unwrap();
    fs::write(&other, "{}").unwrap();
    other
}

#[test]
fn another_app_s_record_that_cannot_be_read_stops_no_act_and_keeps_a_group_that_app_may_need() {
    let machine = Machine::new();
    let other = break_another_app_s_record(&machine);
    machine.put("1", FIRST);
    let unread = machine.told_of("another").unwrap_err().1;
    assert!(unread.contains("another.json cannot be read"), "{unread}");
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);
    assert_eq!(machine.told_of("a-third").unwrap().app, None);
    let act = machine.removal().unwrap();
    let why = "another app may use it, and its record cannot be read";
    assert_eq!(group_rows(&act), [format!("Keeps the group: example, since {why}")]);
    let change = machine.run(&act).unwrap();
    assert_eq!(change.kept_groups[0].why, why);
    assert!(!machine.target().exists());
    assert!(machine.groups().contains("example:"));
    assert_eq!(fs::read_to_string(other).unwrap(), "{}");
}

#[test]
fn a_record_or_an_unnamed_one_in_the_way_leaves_the_recovery_of_every_other_app_alone() {
    for after in 0..=STEPS.len() {
        let machine = Machine::new();
        machine.put("1", FIRST);
        cut_short(&machine, "2", SECOND, after);
        break_another_app_s_record(&machine);
        fs::create_dir(machine.record("another.new")).unwrap();
        machine.files.recover();
        assert!(!machine.aside().exists());
        assert!(machine.holds(if after == STEPS.len() { SECOND } else { FIRST }));
        let kept = machine.files.records.load("example").unwrap().unwrap();
        assert_eq!(kept.under_way, None);
    }
}

#[test]
fn what_was_half_copied_goes_even_while_no_record_can_be_saved() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    cut_short(&machine, "2", SECOND, 2);
    fs::create_dir(machine.record("example.new")).unwrap();
    machine.files.recover();
    assert!(!machine.aside().exists());
    assert_eq!(machine.installed(), [(Some("1".into()), true)]);
    fs::remove_dir(machine.record("example.new")).unwrap();
    machine.files.recover();
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);
    assert!(machine.holds(FIRST));
}

#[test]
fn a_reinstall_that_fails_is_never_told_as_done() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    fs::write(Path::new(&request.from).join("lib/a/one.so"), "own").unwrap();
    let mut said = Vec::new();
    let (_, message) = machine.files.run(&act, &mut |text| said.push(text)).unwrap_err();
    assert_eq!(
        message,
        "Example 1 was not put in place: lib/a/one.so is not the file CrowbarOS lists. /opt/Example is as it was."
    );
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);
}

#[test]
fn an_act_that_comes_after_one_cut_short_says_what_was_settled_first() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    cut_short_a_removal(&machine);
    let act = machine.asked(&machine.list("2", SECOND)).unwrap();
    assert_eq!(
        machine.run(&act).unwrap_err().1,
        "What root has of Example changed since the ask, so ask again. \
         An act that was cut short was settled first, which left none of its files in /opt/Example."
    );
    assert!(machine.is_untouched());

    machine.put("1", FIRST);
    cut_short(&machine, "2", SECOND, 2);
    let act = machine.asked(&machine.list("2", SECOND)).unwrap();
    let (change, said) = machine.run_and_say(&act);
    change.unwrap();
    assert_eq!(
        said,
        [
            "An act that was cut short was settled first, which left Example 1 in /opt/Example.",
            "Put 3 files of Example 2 in /opt/Example."
        ]
    );
}

fn make_unreadable_for_good(folder: &Path) {
    let library = folder.join("lib");
    fs::remove_dir_all(&library).unwrap();
    std::os::unix::fs::symlink("lib", library).unwrap();
}

#[test]
fn an_app_with_files_that_can_never_be_read_can_be_removed_and_installed_again() {
    for (had_one, is_old_unreadable) in [(false, false), (true, false), (true, true)] {
        let what = format!("had one: {had_one}, the old one unreadable: {is_old_unreadable}");
        let broken = || {
            let machine = Machine::new();
            if had_one {
                machine.put("1", FIRST);
            }
            cut_short(&machine, "2", SECOND, STEPS.len());
            make_unreadable_for_good(&machine.target());
            if is_old_unreadable {
                make_unreadable_for_good(&machine.aside());
            }
            machine.files.recover();
            assert!(!is_settled(&machine), "{what}");
            machine
        };

        let machine = broken();
        let removal = machine.removal().unwrap();
        let rows = removal.what_changes().rows;
        assert_eq!(
            (rows[1].label.as_str(), rows[1].value.as_str()),
            ("Files", "3"),
            "{what}"
        );
        let (change, said) = machine.run_and_say(&removal);
        assert_eq!(change.unwrap().version.as_deref(), Some("2"), "{what}");
        assert_eq!(said, ["Removed /opt/Example."], "{what}");
        assert!(machine.is_untouched() && !machine.aside().exists(), "{what}");

        let machine = broken();
        let request = machine.list("2", SECOND);
        let (code, message) = machine.run(&machine.asked(&request).unwrap()).unwrap_err();
        assert_eq!(code, RootErrorCode::Conflict, "{what}");
        let left = if had_one && !is_old_unreadable {
            "Example 1"
        } else {
            "none of its files"
        };
        assert!(
            message.ends_with(&format!("which left {left} in /opt/Example.")),
            "{message}"
        );
        machine.run(&machine.asked(&request).unwrap()).unwrap();
        assert!(is_settled(&machine) && machine.holds(SECOND), "{what}");
    }
}

#[test]
fn a_removal_after_an_act_was_cut_short_leaves_a_folder_made_since_and_fails_on_one_it_cannot_delete() {
    for (had_one, removes) in [(false, false), (true, false), (true, true)] {
        let what = format!("had one: {had_one}, removes: {removes}");
        let broken = || {
            let machine = Machine::new();
            if had_one {
                machine.put("1", FIRST);
            }
            if removes {
                cut_short_a_removal(&machine);
            } else {
                cut_short(&machine, "2", SECOND, STEPS.len());
            }
            machine
        };
        let machine = broken();
        put_one_by_hand(&machine);
        let (change, said) = machine.run_and_say(&machine.removal().unwrap());
        change.unwrap();
        assert_eq!(said, ["Left /opt/Example alone, since CrowbarOS did not put it there."]);
        assert!(is_the_one_put_by_hand(&machine) && !machine.aside().exists());
        assert_eq!(machine.installed(), []);
        assert!(!machine.groups().contains("example:"));

        let stopped_at = |folder: fn(&Machine) -> PathBuf| {
            let machine = broken();
            let removal = machine.removal().unwrap();
            let folder = folder(&machine);
            fs::set_permissions(&folder, Permissions::from_mode(0o555)).unwrap();
            let ended = machine.run(&removal);
            fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
            let (code, message) = ended.unwrap_err();
            assert_eq!(code, RootErrorCode::IoError, "{what}");
            assert!(message.contains("/opt/Example could not be put right"), "{message}");
            assert!(!is_settled(&machine), "{what}");
            (machine, removal)
        };
        let (machine, _) = stopped_at(|machine| machine.dir.path().join("root/opt"));
        machine.files.recover();
        assert!(machine.is_untouched(), "{what}");

        let (machine, removal) = stopped_at(|machine| first_library(&machine.target()).parent().unwrap().into());
        assert!(first_library(&machine.target()).exists(), "{what}");
        let again = machine.removal().unwrap();
        let version = if removes { "1" } else { "2" };
        assert_eq!(
            again.title(),
            format!("Remove Example {version} from the whole machine"),
            "{what}"
        );
        assert_eq!(again.what_changes().rows[1], ActRow::words("Files", "3"), "{what}");
        assert_eq!(again.others, Vec::<String>::new(), "{what}");
        assert_eq!(again, removal, "{what}");
        machine.run(&again).unwrap();
        assert!(machine.is_untouched(), "{what}");
    }
}

#[test]
fn a_folder_that_something_else_makes_or_takes_away_during_the_act_is_not_swapped() {
    let why = "Example 2 was not put in place: something else changed its folder meanwhile. /opt/Example";
    for had_one in [false, true] {
        for makes_one in [false, true] {
            let machine = Machine::new();
            if had_one {
                machine.put("1", FIRST);
            } else if !makes_one {
                continue;
            }
            let ended = cut_short_and(&machine, "2", SECOND, STEPS.len() - 1, |kept, coming| {
                if makes_one {
                    put_one_by_hand(&machine);
                } else {
                    fs::remove_dir_all(machine.target()).unwrap();
                }
                let refusal = machine.files.step(Step::Swap, kept, coming).unwrap_err();
                machine.files.settle_a_failed_put(kept, coming, refusal)
            });
            let left = if makes_one {
                "is there now, and CrowbarOS did not put it there. It is left alone."
            } else {
                "is gone, since something else took it away."
            };
            assert_eq!(ended.unwrap_err().1, format!("{why} {left}"));
            assert!(is_settled(&machine) && !machine.aside().exists());
            if makes_one {
                assert!(is_the_one_put_by_hand(&machine));
                assert_eq!(machine.installed(), []);
            } else {
                assert!(!machine.target().exists());
                assert_eq!(machine.installed(), [(None, false)]);
            }
        }
    }
}

#[test]
fn an_install_past_its_deadline_leaves_the_app_that_was_there() {
    let mut machine = Machine::new();
    machine.put("1", FIRST);
    let act = machine.asked(&machine.list("2", SECOND)).unwrap();
    machine.files.install_deadline = Duration::ZERO;
    assert_eq!(
        machine.run(&act).unwrap_err().1,
        "Example 2 was not put in place: it took longer than 0 minutes. /opt/Example is as it was."
    );
    assert!(machine.holds(FIRST));
    assert_eq!(machine.installed(), [(Some("1".into()), false)]);

    let machine = Machine::new();
    let past = Deadline::after(Duration::ZERO);
    let folder = machine.dir.path();
    let files = machine.list("1", FIRST).files;
    let from = folder.join("staged/1");
    assert_eq!(
        place::check(&files, &from, past).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    let disk = File::open(folder).unwrap();
    let refusal = place::swap(&from, &machine.target(), None, &disk, past).unwrap_err();
    assert_eq!(refusal.kind(), io::ErrorKind::TimedOut);
    assert!(!machine.target().exists());
}

#[test]
fn a_program_in_another_group_than_the_listed_one_is_not_whole() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let release = machine.files.records.load("example").unwrap().unwrap().release.unwrap();
    let is_whole = |release: &Release| {
        let files = machine.files.with_groups(release).unwrap();
        place::is_whole(&machine.target(), &files, machine.files.tree.owner.0).unwrap()
    };
    assert!(is_whole(&release));
    let file = machine.dir.path().join("root/etc/group");
    fs::write(&file, "example:x:4000000:\n").unwrap();
    assert!(!is_whole(&release));
    fs::write(&file, "").unwrap();
    assert!(!is_whole(&release));
}

#[test]
fn a_group_made_for_another_app_is_named_in_the_ask_and_held_to_the_same_rules() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let kept = machine.files.records.load("example").unwrap().unwrap();
    let mut another = Kept::new("another", "/opt/Another");
    another.release = kept.release.clone();
    another.made_groups.clone_from(&kept.made_groups);
    machine.files.save(&another).unwrap();
    machine.files.records.forget("example").unwrap();
    fs::remove_dir_all(machine.target()).unwrap();

    let request = machine.list("1", FIRST);
    let act = machine.asked(&request).unwrap();
    assert_eq!(group_rows(&act), ["Uses the group: example"]);
    machine.run(&act).unwrap();
    machine.run(&machine.removal().unwrap()).unwrap();
    let joined = machine.groups().trim_end().to_string() + "crowbar\n";
    fs::write(machine.dir.path().join("root/etc/group"), joined).unwrap();
    assert!(machine.asked(&request).unwrap_err().1.contains("someone is a member"));
}

#[test]
fn a_group_another_app_uses_stays_and_one_that_is_gone_is_not_named() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let kept = machine.files.records.load("example").unwrap().unwrap();
    let mut another = Kept::new("another", "/opt/Another");
    another.release = kept.release;
    machine.files.save(&another).unwrap();
    let act = machine.removal().unwrap();
    assert_eq!(
        group_rows(&act),
        ["Keeps the group: example, since another app uses it"]
    );
    fs::write(machine.dir.path().join("root/etc/group"), "root:x:0:\n").unwrap();
    let act = machine.removal().unwrap();
    assert_eq!(group_rows(&act), [""; 0]);
    assert_eq!(machine.run(&act).unwrap().kept_groups, []);
}

const INSIDE: &str = "SYSTEM_FILES_TEST_APART";

#[test]
fn only_a_listed_program_in_a_folder_of_root_s_with_nothing_under_way_is_in_place() {
    let machine = Machine::new();
    let in_place = |files: &SystemFiles, program: &str| files.program_in_place("example", program);
    assert!(
        in_place(&machine.files, "example")
            .unwrap_err()
            .contains("none of its files")
    );
    machine.put("1", FIRST);
    fs::write(machine.target().join("added"), "").unwrap();
    fs::set_permissions(machine.target().join("added"), Permissions::from_mode(0o755)).unwrap();
    assert!(in_place(&machine.files, "../Example/example").is_err());
    let done = fs::read(machine.record("example.json")).unwrap();
    cut_short(&machine, "2", SECOND, 0);
    let changing = fs::read(machine.record("example.json")).unwrap();
    let set_mode = |path: &Path, mode| fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    let harm = (
        proptest::array::uniform3(proptest::option::weighted(0.4, 0_u32..0o1000)),
        proptest::option::weighted(0.3, 0_usize..3),
        proptest::bool::weighted(0.2),
        proptest::bool::weighted(0.8),
        proptest::sample::select(vec![
            ("example", 0o755, true),
            ("helper", 0o2755, true),
            ("lib/a/one.so", 0o644, false),
            ("added", 0o755, false),
        ]),
    );
    let checked = TestRunner::default().run(&harm, |(modes, link, is_changing, ours, (program, mode, is_listed))| {
        fs::write(
            machine.record("example.json"),
            if is_changing { &changing } else { &done },
        )
        .unwrap();
        let mut files = SystemFiles::under(machine.dir.path());
        files.tree.owner.0 += u32::from(!ours);
        let opt = machine.target().parent().unwrap().to_path_buf();
        let steps = [opt, machine.target(), machine.target().join(program)];
        let had = [0o755, 0o755, mode];
        let moved = link.map(|index| (&steps[index], machine.dir.path().join("real")));
        if let Some((step, real)) = &moved {
            fs::rename(step, real).unwrap();
            std::os::unix::fs::symlink(real, step).unwrap();
        }
        let now = [
            modes[0].map(|mode| mode | 0o700),
            modes[1].map(|mode| mode | 0o700),
            modes[2],
        ];
        for (step, mode) in steps.iter().zip(now).rev() {
            mode.into_iter().for_each(|mode| set_mode(step, mode));
        }
        let found = in_place(&files, program).ok().map(|meta| meta.ino());
        for (step, mode) in steps.iter().zip(had) {
            set_mode(step, mode);
        }
        if let Some((step, real)) = &moved {
            fs::remove_file(step).unwrap();
            fs::rename(real, step).unwrap();
        }
        let is_as_put = now.iter().zip(had).all(|(now, had)| now.is_none_or(|now| now == had));
        let is_there = is_as_put && link.is_none() && !is_changing && ours && is_listed;
        prop_assert_eq!(found, is_there.then(|| fs::metadata(&steps[2]).unwrap().ino()));
        Ok(())
    });
    checked.unwrap();
    let program = machine.target().join("example");
    fs::rename(&program, machine.dir.path().join("real")).unwrap();
    fs::create_dir(&program).unwrap();
    set_mode(&program, 0o755);
    assert!(in_place(&machine.files, "example").is_err(), "a folder is no program");
}

fn skip(why: &str) {
    assert!(std::env::var_os("CROWBAR_ISOLATION_TESTS").is_none(), "{why}");
    eprintln!("skipped: {why}");
}

fn apart(test: &str) -> bool {
    if std::env::var_os(INSIDE).is_some() {
        return true;
    }
    let unshare = || {
        let mut command = Command::new("unshare");
        command.args(["--user", "--map-user=0", "--map-group=1000", "--mount"]);
        command
    };
    if !unshare().arg("true").status().is_ok_and(|status| status.success()) {
        skip("this system lets no one mount anything without root");
        return false;
    }
    let folder = tempfile::tempdir().unwrap();
    let ended = unshare()
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(format!("root_helper::system_files::tests::{test}"))
        .env(INSIDE, "1")
        .env("TMPDIR", folder.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stdout).into_owned() + &String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success() && said.contains("1 passed"), "{said}");
    false
}

fn mount(args: &[&str], at: &Path) {
    let mounted = Command::new("mount").args(args).arg(at).status().unwrap();
    assert!(mounted.success(), "{args:?}");
}

fn on_a_small_disk() -> Machine {
    let folder = tempfile::tempdir().unwrap();
    mount(&["-t", "tmpfs", "-o", "size=80m,mode=755", "tmpfs"], folder.path());
    Machine::on(folder)
}

#[test]
fn a_full_disk_does_not_stop_the_recovery_that_frees_it() {
    if !apart("a_full_disk_does_not_stop_the_recovery_that_frees_it") {
        return;
    }
    for had_one in [false, true] {
        let machine = on_a_small_disk();
        if had_one {
            machine.put("1", FIRST);
        }
        cut_short(&machine, "2", SECOND, 2);
        let mut copy = File::create(machine.aside().join("example")).unwrap();
        let full = io::copy(&mut io::repeat(1), &mut copy).unwrap_err();
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        machine.files.recover();
        assert!(!machine.aside().exists());
        if had_one {
            assert!(machine.holds(FIRST));
            assert_eq!(machine.installed(), [(Some("1".into()), false)]);
        } else {
            assert!(machine.is_untouched());
        }
    }
}

#[test]
fn files_whose_sizes_wrap_round_to_the_listed_one_are_refused_before_the_ask() {
    if !apart("files_whose_sizes_wrap_round_to_the_listed_one_are_refused_before_the_ask") {
        return;
    }
    let machine = on_a_small_disk();
    let request = machine.list("1", FIRST);
    let largest = i64::MAX.unsigned_abs();
    for (file, size) in [("example", largest), ("helper", largest), ("lib/a/one.so", 15)] {
        let file = File::options().write(true).open(Path::new(&request.from).join(file));
        file.unwrap().set_len(size).unwrap();
    }
    let (_, message) = machine.asked(&request).unwrap_err();
    assert!(message.contains("they are more than the 13 bytes"), "{message}");
}

#[test]
fn nothing_mounted_in_the_folder_is_ever_emptied() {
    if !apart("nothing_mounted_in_the_folder_is_ever_emptied") {
        return;
    }
    let machine = Machine::new();
    let outside = machine.dir.path().join("outside");
    let held = outside.join("held");
    fs::create_dir(&outside).unwrap();
    fs::write(&held, "x").unwrap();
    let bind = ["--bind", outside.to_str().unwrap()];
    machine.put("1", FIRST);
    let shown_before = machine.removal().unwrap();
    let data = machine.target().join("data");
    fs::create_dir(&data).unwrap();
    mount(&bind, &data);
    let why = format!("something is mounted at {}. Unmount it first.", data.display());
    let update = machine.list("2", SECOND);
    for refusal in [
        machine.removal().unwrap_err(),
        machine.asked(&update).unwrap_err(),
        machine.run(&shown_before).unwrap_err(),
    ] {
        assert_eq!(refusal.0, RootErrorCode::Conflict);
        assert!(refusal.1.contains(&why), "{refusal:?}");
    }
    assert!(machine.target().join("helper").exists());

    cut_short_a_removal(&machine);
    machine.files.recover();
    assert!(held.exists() && machine.target().join("helper").exists());
    assert_eq!(machine.installed(), [(Some("1".into()), true)]);

    let machine = Machine::new();
    machine.put("1", FIRST);
    cut_short(&machine, "2", SECOND, STEPS.len());
    let one = machine.aside().join("example");
    mount(&["--bind", held.to_str().unwrap()], &one);
    machine.files.recover();
    assert!(one.exists() && machine.aside().join("helper").exists());
    let (_, message) = machine.removal().unwrap_err();
    assert!(message.contains(&one.display().to_string()), "{message}");
    assert!(Command::new("umount").arg(&one).status().unwrap().success());
    machine.files.recover();
    assert!(machine.holds(SECOND) && !machine.aside().exists());

    for removes in [false, true] {
        let machine = Machine::new();
        machine.put("1", FIRST);
        if removes {
            cut_short_a_removal(&machine);
        } else {
            cut_short(&machine, "2", SECOND, STEPS.len());
        }
        mount(&bind, &machine.target());
        machine.files.recover();
        assert_eq!(machine.installed(), [(Some("1".into()), true)]);
        assert!(held.exists() && machine.groups().contains("example:"));
        let unmounted = Command::new("umount").arg(machine.target()).status();
        assert!(unmounted.unwrap().success());
        machine.files.recover();
        assert!(if removes {
            machine.is_untouched()
        } else {
            machine.holds(SECOND)
        });
    }
}

const UNANSWERED: &str = "exec 5<>/dev/fuse && \
    mount -i -t fuse -o fd=5,rootmode=40000,user_id=0,group_id=1000,allow_other none \"$0\" && \
    echo mounted && exec sleep 60";

#[test]
fn files_on_fuse_are_refused_without_waiting_for_whoever_serves_them() {
    use std::io::BufRead;
    if File::options().read(true).write(true).open("/dev/fuse").is_err() {
        return skip("this system has no FUSE");
    }
    if !apart("files_on_fuse_are_refused_without_waiting_for_whoever_serves_them") {
        return;
    }
    for (place, from) in [
        ("staged/1", "staged/1"),
        ("staged/1/lib", "staged/1"),
        ("staged", "staged/1"),
    ] {
        let machine = Machine::new();
        let request = SystemFilesRequest {
            from: machine.dir.path().join(from).display().to_string(),
            ..machine.list("1", FIRST)
        };
        let mut server = Command::new("sh")
            .args(["-c", UNANSWERED])
            .arg(machine.dir.path().join(place))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        io::BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut said)
            .unwrap();
        assert_eq!(said, "mounted\n");
        let (tell, told) = std::sync::mpsc::channel();
        let dir = machine.dir.path().to_path_buf();
        std::thread::spawn(move || {
            let files = SystemFiles::under(&dir);
            let answer = files.resolve(RootAction::SystemFilesInstall, &serde_json::json!(request));
            tell.send(answer.map(|_| ())).unwrap();
        });
        let answer = told.recv_timeout(Duration::from_secs(10));
        server.kill().unwrap();
        server.wait().unwrap();
        let (_, message) = answer.expect("it waits for the server").unwrap_err();
        assert!(message.contains("it is on a FUSE file system"), "{place}: {message}");
    }
}

#[test]
fn a_folder_that_went_is_told_as_gone_and_can_be_put_back_or_forgotten() {
    let machine = Machine::new();
    for puts_back in [true, false] {
        machine.put("1", FIRST);
        fs::remove_dir_all(machine.target()).unwrap();
        assert_eq!(machine.installed(), [(None, false)]);
        if puts_back {
            machine.put("1", FIRST);
            assert!(machine.holds(FIRST));
        }
        machine.run(&machine.removal().unwrap()).unwrap();
        assert!(machine.is_untouched());
    }
}

#[test]
fn groups_that_cannot_be_read_are_an_error_and_never_missing_ones() {
    let machine = Machine::new();
    let request = machine.list("1", FIRST);
    let file = machine.dir.path().join("root/etc/group");
    fs::write(&file, "root:x:0:\nexample:x::\n").unwrap();
    assert!(
        machine
            .asked(&request)
            .unwrap_err()
            .1
            .contains("the group example has no ID")
    );
    for file in ["root/etc/group", "root/etc/passwd"] {
        let machine = Machine::new();
        let request = machine.list("1", FIRST);
        fs::remove_file(machine.dir.path().join(file)).unwrap();
        let (_, message) = machine.asked(&request).unwrap_err();
        assert!(message.contains("The groups cannot be read"), "{message}");
    }
}

#[test]
fn a_disk_with_no_room_is_refused_before_the_ask() {
    let machine = Machine::new();
    let refusal = place::check_room(&machine.target(), u64::MAX).unwrap_err();
    assert!(refusal.to_string().contains("MiB are free"), "{refusal}");
    place::check_room(&machine.target(), 0).unwrap();
}

fn cut_short(machine: &Machine, version: &str, contents: Contents, after: usize) {
    cut_short_and(machine, version, contents, after, |_, _| ());
}

fn cut_short_and<T>(
    machine: &Machine,
    version: &str,
    contents: Contents,
    after: usize,
    then: impl FnOnce(&mut Kept, &Coming<'_>) -> T,
) -> T {
    let request = machine.list(version, contents);
    let act = machine.asked(&request).unwrap();
    let Change::Install { from, release, .. } = &act.change else {
        unreachable!();
    };
    let kept = machine.files.records.load("example").unwrap();
    let mut kept = kept.unwrap_or_else(|| Kept::new("example", "/opt/Example"));
    let coming = machine.files.coming(&kept, from, release).unwrap();
    machine.files.record(&mut kept, &coming, None).unwrap();
    for step in STEPS.into_iter().take(after) {
        machine.files.step(step, &mut kept, &coming).unwrap();
    }
    then(&mut kept, &coming)
}

fn cut_short_a_removal(machine: &Machine) {
    let mut kept = machine.files.records.load("example").unwrap().unwrap();
    kept.under_way = Some(UnderWay::Removing {
        was: place::identity(&machine.target()).unwrap(),
    });
    machine.files.save(&kept).unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn an_act_cut_short_anywhere_leaves_the_old_app_or_the_new_one_whole(
        had_one in any::<bool>(),
        after in 0..=STEPS.len(),
        half_copied in any::<bool>(),
    ) {
        let machine = Machine::new();
        if had_one {
            machine.put("1", FIRST);
        }
        cut_short(&machine, "2", SECOND, after);
        let aside = machine.aside();
        if half_copied && after == 2 {
            fs::write(aside.join("example"), "sec").unwrap();
            fs::remove_file(aside.join("helper")).unwrap();
        }
        prop_assert_eq!(machine.installed(), [(had_one.then(|| "1".to_string()), true)]);

        let again = SystemFiles::under(machine.dir.path());
        again.recover();

        prop_assert!(!aside.exists());
        let is_new = after == STEPS.len();
        match (is_new, had_one) {
            (true, _) => prop_assert!(machine.holds(SECOND)),
            (false, true) => prop_assert!(machine.holds(FIRST)),
            (false, false) => prop_assert!(machine.is_untouched()),
        }
        if is_new || had_one {
            let version = if is_new { "2" } else { "1" };
            prop_assert_eq!(machine.installed(), [(Some(version.to_string()), false)]);
            prop_assert!(machine.groups().contains("example:"));
            machine.run(&machine.removal().unwrap()).unwrap();
        }
        prop_assert!(machine.is_untouched());
    }
}

#[test]
fn a_program_that_runs_through_an_update_is_still_known_as_that_program() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let program = machine.target().join("example");
    fs::copy("/bin/cat", &program).unwrap();
    let old = Running::start(&program);
    let is_known = || old.runs().may_be_one_of([program.as_path()].into_iter());
    assert!(is_known());

    cut_short(&machine, "2", SECOND, STEPS.len());
    assert!(machine.holds(SECOND) && machine.aside().exists());
    assert!(is_known(), "the folders are swapped");

    machine.files.recover();
    assert!(machine.holds(SECOND) && !machine.aside().exists());
    assert!(is_known(), "the old folder is gone");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Harm {
    Changed,
    Unreadable,
}

fn first_library(folder: &Path) -> PathBuf {
    let paths = [FIRST, SECOND].concat().into_iter().map(|(path, ..)| folder.join(path));
    paths
        .filter(|path| path.starts_with(folder.join("lib")))
        .find(|path| path.exists())
        .unwrap()
}

fn harm(folder: &Path, how: Harm) {
    let library = first_library(folder);
    match how {
        Harm::Changed => fs::write(library, "own").unwrap(),
        Harm::Unreadable => fs::set_permissions(folder.join("lib"), Permissions::from_mode(0o000)).unwrap(),
    }
}

fn make_readable(folder: &Path) {
    if folder.join("lib").exists() {
        fs::set_permissions(folder.join("lib"), Permissions::from_mode(0o755)).unwrap();
    }
}

fn put_one_by_hand(machine: &Machine) {
    if machine.target().exists() {
        fs::remove_dir_all(machine.target()).unwrap();
    }
    fs::create_dir(machine.target()).unwrap();
    fs::write(machine.target().join("mine"), "mine").unwrap();
}

fn is_the_one_put_by_hand(machine: &Machine) -> bool {
    fs::read_to_string(machine.target().join("mine")).is_ok_and(|held| held == "mine")
        && fs::read_dir(machine.target()).unwrap().count() == 1
}

fn is_settled(machine: &Machine) -> bool {
    let kept = machine.files.records.load("example").unwrap();
    kept.is_none_or(|kept| kept.under_way.is_none())
}

fn settle_what_was_cut_short(had_one: bool, after: usize, by_hand: bool, in_place: Option<Harm>, beside: Option<Harm>) {
    let what = format!("had one: {had_one}, after {after}, by hand: {by_hand}, {in_place:?}, beside {beside:?}");
    let machine = Machine::new();
    if had_one {
        machine.put("1", FIRST);
    }
    cut_short(&machine, "2", SECOND, after);
    if by_hand {
        put_one_by_hand(&machine);
    }
    for (folder, how) in [(machine.target(), in_place), (machine.aside(), beside)] {
        if let Some(how) = how {
            harm(&folder, how);
        }
    }
    machine.files.recover();
    if !is_settled(&machine) {
        assert!([in_place, beside].contains(&Some(Harm::Unreadable)), "{what}");
        make_readable(&machine.target());
        make_readable(&machine.aside());
        machine.files.recover();
    }
    make_readable(&machine.target());
    assert!(is_settled(&machine) && !machine.aside().exists(), "{what}");

    let is_swapped = after == STEPS.len();
    let is_changed = |side: Option<Harm>| side == Some(Harm::Changed);
    let left = match (is_swapped, had_one) {
        _ if by_hand => None,
        (true, _) if !is_changed(in_place) => Some(("2", SECOND)),
        (true, true) if !is_changed(beside) => Some(("1", FIRST)),
        (false, true) => Some(("1", FIRST)),
        _ => None,
    };
    let is_gone = had_one && !by_hand && left.is_none();
    let version = left.map(|(version, _)| Some(version.to_string()));
    let told = version.or(is_gone.then_some(None)).map(|version| (version, false));
    assert_eq!(machine.installed(), Vec::from_iter(told), "{what}");
    assert_eq!(
        machine.groups().contains("example:"),
        left.is_some() || is_gone,
        "{what}"
    );
    match left {
        Some(_) if !is_swapped && is_changed(in_place) => {
            let library = first_library(&machine.target());
            assert_eq!(fs::read_to_string(library).unwrap(), "own", "{what}");
        }
        Some((_, contents)) => assert!(machine.holds(contents), "{what}"),
        None if by_hand => assert!(is_the_one_put_by_hand(&machine), "{what}"),
        None => assert!(!machine.target().exists(), "{what}"),
    }
    if is_swapped && !by_hand {
        machine.put("2", SECOND);
        machine.run(&machine.removal().unwrap()).unwrap();
        assert!(machine.is_untouched(), "{what}");
    }
}

#[test]
fn a_recovery_that_is_done_leaves_a_record_a_folder_and_a_group_that_agree() {
    let harms = [None, Some(Harm::Changed), Some(Harm::Unreadable)];
    let every_harm = |had_one: bool, after: usize| {
        let is_swapped = after == STEPS.len();
        let is_beside = if is_swapped { had_one } else { after >= 2 };
        for beside in harms.into_iter().take(if is_beside { 3 } else { 1 }) {
            settle_what_was_cut_short(had_one, after, true, None, beside);
            for in_place in harms.into_iter().take(if had_one || is_swapped { 3 } else { 1 }) {
                settle_what_was_cut_short(had_one, after, false, in_place, beside);
            }
        }
    };
    std::thread::scope(|scope| {
        for had_one in [false, true] {
            for after in 0..=STEPS.len() {
                scope.spawn(move || every_harm(had_one, after));
            }
        }
    });
}

#[test]
fn a_put_that_fails_after_the_swap_is_told_as_done_only_with_the_new_release_whole_in_place() {
    let befores = [None, Some(("1", FIRST)), Some(("2", SECOND))];
    let harms = [(false, false), (false, true), (true, false), (true, true)];
    for (before, (in_place, beside)) in befores
        .into_iter()
        .flat_map(|before| harms.map(|harms| (before, harms)))
    {
        if before.is_none() && beside {
            continue;
        }
        let what = format!("before: {before:?}, changed in place: {in_place}, beside: {beside}");
        let machine = Machine::new();
        if let Some((version, contents)) = before {
            machine.put(version, contents);
        }
        let ended = cut_short_and(&machine, "2", SECOND, STEPS.len(), |kept, coming| {
            for (folder, is_changed) in [(machine.target(), in_place), (machine.aside(), beside)] {
                if is_changed {
                    harm(&folder, Harm::Changed);
                }
            }
            let refusal = failed("Example 2 was not put in place", "the disk failed.");
            machine.files.settle_a_failed_put(kept, coming, refusal)
        });
        let why = "Example 2 was not put in place: the disk failed. /opt/Example";
        let (told, left) = match before {
            _ if !in_place => (None, Some(("2", SECOND))),
            Some(_) if beside => (Some("is gone, since what was put there did not stay whole"), None),
            _ => (Some("is as it was"), before),
        };
        assert_eq!(
            ended.err().map(|(_, message)| message),
            told.map(|told| format!("{why} {told}.")),
            "{what}"
        );
        assert_eq!(machine.target().exists(), left.is_some(), "{what}");
        assert!(left.is_none_or(|(_, contents)| machine.holds(contents)), "{what}");
        let version = left.map(|(version, _)| version.to_string());
        let recorded = (version.is_some() || before.is_some()).then_some((version, false));
        assert_eq!(machine.installed(), Vec::from_iter(recorded), "{what}");
    }
}

#[test]
fn a_recovery_cut_short_itself_is_finished_by_the_next_one() {
    type Way = (bool, Option<&'static str>, fn(&Machine));
    let ways: [Way; 5] = [
        (true, Some("1"), |machine| {
            crate::sys::exchange(&machine.aside(), &machine.target()).unwrap();
        }),
        (true, Some("1"), |machine| {
            crate::sys::exchange(&machine.aside(), &machine.target()).unwrap();
            fs::remove_file(machine.aside().join("helper")).unwrap();
        }),
        (false, None, |machine| {
            fs::remove_file(machine.target().join("example")).unwrap();
        }),
        (true, None, |machine| {
            harm(&machine.aside(), Harm::Changed);
            fs::remove_file(machine.target().join("example")).unwrap();
        }),
        (true, None, |machine| {
            harm(&machine.aside(), Harm::Changed);
            fs::remove_dir_all(machine.target()).unwrap();
        }),
    ];
    for (had_one, left, cut_the_recovery) in ways {
        let machine = Machine::new();
        if had_one {
            machine.put("1", FIRST);
        }
        cut_short(&machine, "2", SECOND, STEPS.len());
        harm(&machine.target(), Harm::Changed);
        cut_the_recovery(&machine);
        machine.files.recover();
        assert!(is_settled(&machine) && !machine.aside().exists());
        assert_eq!(machine.target().exists(), left.is_some());
        assert_eq!(machine.groups().contains("example:"), had_one);
        let told = had_one.then(|| (left.map(String::from), false));
        assert_eq!(machine.installed(), Vec::from_iter(told));
        assert!(left.is_none() || machine.holds(FIRST));
    }
}

#[test]
fn a_folder_made_by_hand_after_a_removal_was_cut_short_is_left_alone() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    cut_short_a_removal(&machine);
    put_one_by_hand(&machine);
    machine.files.recover();
    assert!(is_the_one_put_by_hand(&machine));
    assert_eq!(machine.installed(), []);
}

#[test]
fn a_file_that_cannot_be_read_is_an_error_and_never_another_content() {
    let machine = Machine::new();
    let files = machine.list("1", FIRST).files;
    let from = machine.dir.path().join("staged/1");
    fs::set_permissions(from.join("helper"), Permissions::from_mode(0o000)).unwrap();
    let refusal = place::check(&files, &from, Deadline::NONE).unwrap_err();
    assert_eq!(refusal.to_string(), "helper cannot be read");
    fs::write(from.join("example"), "own").unwrap();
    let refusal = place::check(&files, &from, Deadline::NONE).unwrap_err();
    assert_eq!(refusal.to_string(), "example is not the file CrowbarOS lists");
}

#[test]
fn the_app_s_own_group_is_refused_with_an_id_of_the_system_s_and_named_once_someone_joined() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    let update = machine.list("2", SECOND);
    let shown_before = machine.asked(&update).unwrap();
    let group = machine.dir.path().join("root/etc/group");
    let own = machine.groups();
    fs::write(&group, own.trim_end().to_string() + "crowbar\n").unwrap();
    assert!(
        machine
            .run(&shown_before)
            .unwrap_err()
            .1
            .contains("changed since the ask")
    );
    let act = machine.asked(&update).unwrap();
    assert_eq!(group_rows(&act), ["Uses the group: example, and someone is a member"]);
    machine.run(&act).unwrap();
    assert!(machine.holds(SECOND));

    let act = machine.asked(&update).unwrap();
    fs::write(&group, "root:x:0:\nexample:x:901:\n").unwrap();
    for refusal in [machine.asked(&update).unwrap_err(), machine.run(&act).unwrap_err()] {
        assert_eq!(refusal.0, RootErrorCode::Conflict);
        assert!(refusal.1.contains("its ID is 901, one of the system's"), "{refusal:?}");
    }
    assert!(machine.holds(SECOND));
}

#[test]
fn a_removal_cut_short_is_finished_at_the_next_start() {
    let machine = Machine::new();
    machine.put("1", FIRST);
    cut_short_a_removal(&machine);
    fs::remove_file(machine.target().join("example")).unwrap();
    assert_eq!(machine.installed(), [(Some("1".into()), true)]);
    machine.files.recover();
    assert!(machine.is_untouched());
}

#[test]
fn the_ask_shows_the_release_its_groups_and_every_file_with_its_permissions() {
    let machine = Machine::new();
    let act = machine.asked(&machine.list("1", FIRST)).unwrap();
    assert_eq!(
        ResolvedAct::SystemFiles(Box::new(act)).ask().text(),
        "Install Example 1 for the whole machine\n\
1. What changes\n   \
   These are the files of the release CrowbarOS lists. Only root can change them.\n   \
   Folder: /opt/Example\n   Files: 3\n   Adds the group: example\n\
2. Example: files with a group's permissions\n   \
   Each of these runs in a group of its own, so the app can tell it from other programs. None runs as root.\n   \
   2755, example: helper\n\
3. Example: files and their permissions\n   0755: example\n   0644: lib/a/one.so"
    );
    machine.put("1", FIRST);
    let update = machine.asked(&machine.list("2", SECOND)).unwrap();
    assert_eq!(
        update
            .what_changes()
            .rows
            .iter()
            .map(|row| &row.label)
            .collect::<Vec<_>>(),
        ["Folder", "Files", "Replaces"]
    );
    let removal = ResolvedAct::SystemFiles(Box::new(machine.removal().unwrap()))
        .ask()
        .text();
    assert!(
        removal.starts_with(
            "Remove Example 1 from the whole machine\n\
1. What changes\n   \
   The folder goes with all it holds. What the app keeps in a home stays there.\n   \
   Folder: /opt/Example\n   Files: 3\n   Removes the group: example\n"
        ),
        "{removal}"
    );
    assert!(removal.contains("0644: lib/a/one.so"), "{removal}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn the_longest_list_fits_a_request_and_its_ask_fits_fulcrum_and_shows_each_file(
        count in prop_oneof![Just(MAX_SYSTEM_FILES), 1..=MAX_SYSTEM_FILES],
        programs in 0..=MAX_GROUP_PROGRAMS,
        others in prop_oneof![Just(MAX_OTHERS), 0..=MAX_OTHERS],
        long in 1_usize..=156,
        is_removal in any::<bool>(),
        removed in 0..=MAX_GROUP_PROGRAMS,
        others_beside in prop_oneof![Just(MAX_ACTS_BESIDE_SYSTEM_FILES), 0..=MAX_ACTS_BESIDE_SYSTEM_FILES],
    ) {
        let file = |number: usize| SystemFile {
            mode: if number < programs { SystemFileMode::GroupProgram } else { SystemFileMode::Program },
            group: if number < programs { format!("{number:02}{}", "g".repeat(30)) } else { "root".into() },
            ..SystemFile::of_root(format!("{number:03}{}", "p".repeat(long)), true, "0".repeat(64))
        };
        let files: Vec<SystemFile> = (0..count).map(file).collect();
        let request = SystemFilesRequest {
            name: "n".repeat(64),
            version: "1".repeat(64),
            from: format!("/{}", "f".repeat(4000)),
            files: files.clone(),
        };
        let frame = serde_json::to_vec(&RootAct::system_files_install(&request)).unwrap();
        prop_assert!(frame.len() < MAX_REQUEST_FRAME);
        let release = Release {
            title: "\u{4e00}".repeat(40),
            version: request.version,
            list_sha256: "0".repeat(64),
            files: files.clone(),
            bytes: 1,
        };
        let named: Vec<String> = release.groups().into_iter().map(String::from).collect();
        let (adds, uses) = named.split_at(named.len() / 2);
        let (uses, joined) = uses.split_at(uses.len() / 2);
        let made: Vec<String> = (0..MAX_GROUP_PROGRAMS).map(|number| format!("{number:032}")).collect();
        let (removes, keeps) = made.split_at(removed);
        let keeps = keeps.iter().map(|name| SystemFilesGroupKept { name: name.clone(), why: "another app may use it, and its record cannot be read".into() });
        let groups = Groups { adds: adds.to_vec(), uses: uses.to_vec(), joined: joined.to_vec(), removes: removes.to_vec(), keeps: keeps.collect() };
        let groups = if is_removal { Groups { adds: Vec::new(), uses: Vec::new(), joined: Vec::new(), ..groups } } else { groups };
        let act = SystemFilesAct {
            name: request.name,
            title: release.title.clone(),
            folder: "/opt/Example".into(),
            change: if is_removal {
                Change::Remove { release: Some(release) }
            } else {
                Change::Install { from: request.from.into(), replaces: Some("1".repeat(64)), release }
            },
            groups,
            others: (0..others).map(|number| format!("{number:03}{}", "\u{1f600}".repeat(50))).collect(),
        };
        let act = ResolvedAct::SystemFiles(Box::new(act));
        let packages: Vec<String> = (0..MAX_PACKAGES_PER_ACT).map(|number| format!("{number:02}{}", "p".repeat(62))).collect();
        let service = if is_removal { ServiceAct::Disable } else { ServiceAct::Enable };
        let services = (0..4).map(|number| RootAct::service(service, &format!("{number}{}", "s".repeat(62))));
        let command = RootAct::Command { argv: vec!["/usr/bin/c".into(), "w".repeat(1000)], cwd: "/".into() };
        let beside = std::iter::once(RootAct::software_install(&packages, Some(true))).chain(services).chain(std::iter::repeat_n(command, MAX_ACTS_BESIDE_SYSTEM_FILES));
        let beside: Vec<_> = beside.take(others_beside).map(|act| ResolvedAct::resolve(&act, &|| true).unwrap()).collect();
        let list = ResolvedPlan::Batch(beside.iter().cloned().chain([act.clone()]).collect());
        for (ask, others) in [(ResolvedPlan::Single(act).ask_act(), 0), (list.ask_act(), others_beside)] {
            prop_assert!(ask.words_bytes() <= MAX_FULCRUM_ACT_BYTES);
            let thread = CallerIdentity::Thread { thread_id: "t".repeat(255) };
            let frame = serde_json::to_vec(&FulcrumAskRequest::ask_for("r".repeat(64), &thread, ask.clone())).unwrap();
            prop_assert!(frame.len() <= MAX_FULCRUM_FRAME);
            let AskAct::Batch(batch) = ask else { return Err(TestCaseError::fail("a list of parts")) };
            prop_assert!(batch.acts.len() <= MAX_BATCH_ACTS, "{} parts", batch.acts.len());
            prop_assert!(batch.title.len() <= 256);
            let mut rows = Vec::new();
            for act in &batch.acts {
                prop_assert!((1..=16).contains(&act.rows.len()));
                prop_assert!(act.rows.iter().all(|row| !row.value.is_empty() && row.label.len() <= 256));
                rows.extend(act.rows.iter().map(|row| row.value.as_str()));
            }
            prop_assert!(files.iter().all(|file| rows.contains(&file.path.as_str())));
            for (part, beside) in batch.acts.iter().zip(&beside[..others]) {
                prop_assert_eq!(part, &beside.words());
            }
        }
    }
}
